//! The app cage runs. Each line it prints starting with `app ` is a report for the test, and
//! lines starting with `log ` are the runtime's debug log.
//!
//! The main window is the counter from the README with a menu button. Keys pressed in it open,
//! change and close the other windows:
//!
//! - `n` opens a second toplevel, `x` closes it, and `t` in it renames it.
//! - `d` opens a dialog centered over the main window that cannot be resized, and `r` in it
//!   switches whether it can.
//! - `p` opens a panel on the layer shell, `m` moves it between the top and bottom edges, `h`
//!   makes it taller and `k` closes it.
//! - `o` opens a transparent overlay that takes the keyboard.
//! - `g` opens a resizable window over the main one that shows the text and scrolling lab.
//! - `i` switches the main window's icon.
//! - `c`, `f` and `s` switch the title bar style, `t` renames the window and `u` toggles
//!   fullscreen.
//!
//! In the menu, `r` moves the menu 100 pixels to the right.
use super::{APP_ID, DIALOG_APP_ID, RENAMED, RESIZE_APP_ID, SECOND_APP_ID, TITLE};
use std::{process::ExitCode, sync::Arc};
use thornyui_app::{
    Anchor, App, AppContext, AppEvent, Decorations, Element, Icon, Key, KeyboardInteractivity,
    Layer, LayerSettings, PopupEdge, PopupPlacement, PopupSettings, ScrollbarVisibility, Size,
    ToplevelSettings, WidgetExt, WindowAction, WindowId, WindowState, hstack,
    thornyui::{Accent, Image, Theme, ThemeOptions, Transparency, rgba},
    vstack,
    widgets::{
        button, carousel, list_view, multiline_text, text, text_area, text_input, title_bar,
    },
    window::Overflow,
};

/// The main window's first icon color, straight RGBA.
pub(super) const RED: [u8; 4] = [0xe1, 0x40, 0x40, 0xff];
/// The main window's second icon color.
pub(super) const BLUE: [u8; 4] = [0x40, 0x60, 0xe1, 0xff];
/// The second window's panel fill and accent.
pub(super) const SECOND_FILL: u32 = 0x2030_40ff;
pub(super) const SECOND_ACCENT: u32 = 0x003a_8ee6;
/// The menus' panel fill.
pub(super) const MENU_FILL: u32 = 0x4030_4aff;
/// The panel's fill.
pub(super) const PANEL_FILL: u32 = 0x102a_20ff;
/// The overlay's fill, which it never paints because it is transparent.
pub(super) const OVERLAY_FILL: u32 = 0x6020_20ff;
/// The resizable window's background, which sets it apart from the main window behind it.
pub(super) const RESIZE_FILL: u32 = 0x2a20_38ff;

/// The decorations the main window asks for. Keys switch between them.
#[derive(Clone, Copy, Debug, Default)]
enum Style {
    /// The default: the built-in title bar unless the compositor insists on decorating.
    #[default]
    Standard,
    /// A taller title bar with its own title and a button, even when the compositor insists on
    /// decorating.
    Custom,
    /// No title bar.
    Frameless,
}

/// Which screen the main window renders.
#[derive(Clone, Copy, Debug, Default)]
enum MainMode {
    #[default]
    Counter,
    Lab,
    SurfaceFit,
    SurfaceOverflow,
}

#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches the keys flip"
)]
struct Demo {
    mode: MainMode,
    count: i32,
    value: String,
    lab_input: String,
    lab_area: String,
    style: Style,
    fullscreen: bool,
    renamed: bool,
    blue_icon: bool,
    second: Option<WindowId>,
    second_count: i32,
    second_renamed: bool,
    dialog: Option<WindowId>,
    dialog_resizable: bool,
    resizable: Option<WindowId>,
    menu: Option<WindowId>,
    submenu: Option<WindowId>,
    panel: Option<WindowId>,
    panel_menu: Option<WindowId>,
    panel_bottom: bool,
    panel_tall: bool,
    overlay: Option<WindowId>,
    overlay_text: String,
}

#[derive(Clone, Debug)]
enum Message {
    Increment,
    Reset,
    Edited(String),
    Submit,
    Key(WindowId, Key),
    Fullscreen(bool),
    Report(String),
    Closed(WindowId),
    OpenMenu,
    OpenSubmenu,
    MenuItem(&'static str),
    SecondAdd,
    DialogOk,
    PanelLaunch,
    PanelRun,
    OverlayEdited(String),
    OverlaySubmit,
    LabInput(String),
    LabInputSubmit,
    LabArea(String),
    LabAreaSubmit,
    LabRow(usize),
    LabCard(usize),
}

fn report(line: impl AsRef<str>) {
    println!("app {}", line.as_ref());
}

fn solid(color: [u8; 4]) -> Arc<Image> {
    Arc::new(Image::from_rgba(16, 16, color.repeat(16 * 16)).expect("a valid icon"))
}

fn themed(fill: u32, accent: Option<u32>) -> Theme {
    let mut options = ThemeOptions {
        transparency: Transparency::Opaque,
        ..ThemeOptions::default()
    };
    if let Some(accent) = accent {
        options.accent = Accent(accent);
    }
    let mut theme = Theme::new(options);
    theme.panel_fill = rgba(fill);
    theme
}

impl Demo {
    fn main_key(&mut self, character: &str, cx: &mut AppContext<'_, Message>) {
        match character {
            "c" => self.style = Style::Custom,
            "f" => self.style = Style::Frameless,
            "s" => self.style = Style::Standard,
            "t" => self.renamed = true,
            "u" => cx.window_action(WindowId::MAIN, WindowAction::Fullscreen(!self.fullscreen)),
            "i" => self.blue_icon = !self.blue_icon,
            "n" if self.second.is_none() => {
                self.second = Some(cx.open(ToplevelSettings {
                    size: Size::new(500.0, 300.0),
                    app_id: Some(SECOND_APP_ID.to_owned()),
                    ..ToplevelSettings::default()
                }));
            }
            "x" => {
                if let Some(second) = self.second {
                    cx.close(second);
                }
            }
            "d" if self.dialog.is_none() => {
                self.dialog_resizable = false;
                self.dialog = Some(cx.open(ToplevelSettings {
                    size: Size::new(360.0, 200.0),
                    app_id: Some(DIALOG_APP_ID.to_owned()),
                    parent: Some(WindowId::MAIN),
                    resizable: false,
                    ..ToplevelSettings::default()
                }));
            }
            "g" if self.resizable.is_none() => {
                self.resizable = Some(cx.open(ToplevelSettings {
                    size: Size::new(480.0, 320.0),
                    app_id: Some(RESIZE_APP_ID.to_owned()),
                    parent: Some(WindowId::MAIN),
                    ..ToplevelSettings::default()
                }));
            }
            "p" if self.panel.is_none() => {
                self.panel_bottom = false;
                self.panel_tall = false;
                self.panel = Some(cx.open(LayerSettings::bar(Anchor::TOP, 40.0)));
            }
            "m" => {
                if let Some(panel) = self.panel {
                    self.panel_bottom = !self.panel_bottom;
                    let edge = if self.panel_bottom {
                        Anchor::BOTTOM
                    } else {
                        Anchor::TOP
                    };
                    cx.window_action(
                        panel,
                        WindowAction::SetAnchor(edge | Anchor::LEFT | Anchor::RIGHT),
                    );
                }
            }
            "h" => {
                if let Some(panel) = self.panel {
                    self.panel_tall = !self.panel_tall;
                    let height = if self.panel_tall { 60 } else { 40 };
                    #[expect(clippy::cast_precision_loss, reason = "small heights")]
                    let size = Size::new(0.0, height as f32);
                    cx.window_action(panel, WindowAction::SetSize(size));
                    cx.window_action(panel, WindowAction::SetExclusiveZone(height));
                }
            }
            "k" => {
                if let Some(panel) = self.panel {
                    cx.close(panel);
                }
            }
            "o" if self.overlay.is_none() => {
                self.overlay = Some(cx.open(LayerSettings {
                    layer: Layer::Overlay,
                    anchor: Anchor::NONE,
                    size: Size::new(360.0, 120.0),
                    keyboard: KeyboardInteractivity::Exclusive,
                    namespace: "overlay".to_owned(),
                    transparent: true,
                    ..LayerSettings::default()
                }));
            }
            "w" => self.mode = MainMode::Lab,
            "v" => {
                self.mode = match self.mode {
                    MainMode::SurfaceFit => MainMode::SurfaceOverflow,
                    _ => MainMode::SurfaceFit,
                };
            }
            "b" => Self::report_probe(cx),
            _ => {}
        }
    }

    fn report_probe(cx: &mut AppContext<'_, Message>) {
        for name in [
            "short-item",
            "row-0",
            "card-0",
            "surf-top",
            "lab-list",
            "lab-carousel",
            "lab-area",
        ] {
            if let Some(bounds) = cx.bounds(WindowId::MAIN, name) {
                report(format!(
                    "probe {name} {} {} {} {}",
                    bounds.x, bounds.y, bounds.width, bounds.height
                ));
            }
        }
        report("probe done");
    }

    fn open_menu(&mut self, cx: &mut AppContext<'_, Message>) {
        let Some(anchor) = cx.bounds(WindowId::MAIN, "menu") else {
            report("error the menu button has no bounds");
            return;
        };
        let placement = PopupPlacement::below(anchor, Size::new(200.0, 120.0));
        self.menu = Some(cx.open(PopupSettings::new(WindowId::MAIN, placement)));
    }

    fn open_submenu(&mut self, cx: &mut AppContext<'_, Message>) {
        let Some(menu) = self.menu else {
            return;
        };
        let Some(anchor) = cx.bounds(menu, "item-more") else {
            report("error the submenu item has no bounds");
            return;
        };
        let placement = PopupPlacement {
            anchor: PopupEdge::TopRight,
            gravity: PopupEdge::BottomRight,
            ..PopupPlacement::below(anchor, Size::new(160.0, 60.0))
        };
        self.submenu = Some(cx.open(PopupSettings::new(menu, placement)));
    }

    fn main_view(&self) -> Element<Message> {
        match self.mode {
            MainMode::Counter => vstack![
                text(format!("Count: {}", self.count))
                    .size(20.0)
                    .name("count"),
                hstack![
                    button("Increment")
                        .primary()
                        .on_press(Message::Increment)
                        .name("increment"),
                    button("Reset").on_press(Message::Reset).name("reset"),
                    button("Menu").on_press(Message::OpenMenu).name("menu"),
                ],
                text_input("Type here", self.value.clone())
                    .on_input(Message::Edited)
                    .on_submit(Message::Submit)
                    .name("input"),
                text(format!("You typed: {}", self.value)),
            ]
            .padding(24.0)
            .into(),
            MainMode::Lab => self.lab_view(),
            MainMode::SurfaceFit => Self::surface_view(4),
            MainMode::SurfaceOverflow => Self::surface_view(45),
        }
    }

    fn lab_view(&self) -> Element<Message> {
        let short_list = list_view([]).width(460.0).height(76.0).padding(8.0).push(
            button("Short item")
                .on_press(Message::LabRow(999))
                .name("short-item"),
        );

        let mut tall_list = list_view([])
            .width(460.0)
            .height(220.0)
            .spacing(6.0)
            .padding(8.0)
            .scrollbars(ScrollbarVisibility::Always);
        for index in 0..24 {
            tall_list = tall_list.push(
                button(format!("Row {index}"))
                    .on_press(Message::LabRow(index))
                    .name(format!("row-{index}")),
            );
        }

        let mut strip = carousel([])
            .width(460.0)
            .height(56.0)
            .spacing(8.0)
            .padding(8.0)
            .snap(true)
            .scrollbars(ScrollbarVisibility::Always);
        for index in 0..10 {
            strip = strip.push(
                button(format!("Card {index}"))
                    .on_press(Message::LabCard(index))
                    .name(format!("card-{index}")),
            );
        }

        let left = vstack![
            multiline_text("Plain label\nNot selectable by default").name("plain-label"),
            multiline_text("Alpha beta gamma\nSecond selectable line")
                .selectable(true)
                .name("sel-label"),
            text_input("Paste here", self.lab_input.clone())
                .on_input(Message::LabInput)
                .on_submit(Message::LabInputSubmit)
                .width(460.0)
                .name("lab-input"),
            text_area("Multi-line editor", self.lab_area.clone())
                .on_input(Message::LabArea)
                .on_submit(Message::LabAreaSubmit)
                .width(460.0)
                .height(120.0)
                .scrollbars(ScrollbarVisibility::Always)
                .name("lab-area"),
            strip.name("lab-carousel"),
        ]
        .spacing(10.0);

        let right =
            vstack![short_list.name("short-list"), tall_list.name("lab-list"),].spacing(12.0);

        hstack![left, right].padding(16.0).spacing(16.0).into()
    }

    fn surface_view(rows: usize) -> Element<Message> {
        let mut items: Vec<Element<Message>> = Vec::with_capacity(rows);
        for index in 0..rows {
            let label = text(format!("Surface line {index}"));
            items.push(if index == 0 {
                label.name("surf-top")
            } else if index + 1 == rows {
                label.name("surf-bottom")
            } else {
                label.into()
            });
        }
        thornyui_app::widgets::vstack(items)
            .padding(16.0)
            .spacing(12.0)
            .into()
    }
}

impl App for Demo {
    type Message = Message;

    #[expect(clippy::too_many_lines, reason = "one arm per message of a test app")]
    fn update(&mut self, message: Message, cx: &mut AppContext<'_, Message>) {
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
            Message::Key(window, key) => {
                report(format!("key {window} {key:?}"));
                let Key::Character(character) = key else {
                    return;
                };
                if window == WindowId::MAIN {
                    self.main_key(&character, cx);
                } else if Some(window) == self.second && character == "t" {
                    self.second_renamed = true;
                } else if Some(window) == self.dialog && character == "r" {
                    self.dialog_resizable = !self.dialog_resizable;
                    cx.window_action(window, WindowAction::SetResizable(self.dialog_resizable));
                } else if Some(window) == self.menu
                    && character == "r"
                    && let Some(anchor) = cx.bounds(WindowId::MAIN, "menu")
                {
                    let moved = thornyui_app::thornyui::Bounds::new(
                        anchor.x + 100.0,
                        anchor.y,
                        anchor.width,
                        anchor.height,
                    );
                    let placement = PopupPlacement::below(moved, Size::new(200.0, 120.0));
                    cx.window_action(window, WindowAction::Reposition(placement));
                }
            }
            Message::Fullscreen(fullscreen) => {
                self.fullscreen = fullscreen;
                report(format!("fullscreen {fullscreen}"));
            }
            Message::Report(line) => report(line),
            Message::Closed(window) => {
                report(format!("{window} closed"));
                for slot in [
                    &mut self.second,
                    &mut self.dialog,
                    &mut self.menu,
                    &mut self.submenu,
                    &mut self.panel,
                    &mut self.panel_menu,
                    &mut self.overlay,
                ] {
                    if *slot == Some(window) {
                        *slot = None;
                    }
                }
            }
            Message::OpenMenu => self.open_menu(cx),
            Message::OpenSubmenu => self.open_submenu(cx),
            Message::MenuItem(item) => {
                report(format!("menu {item}"));
                if let Some(menu) = self.menu {
                    cx.close(menu);
                }
            }
            Message::SecondAdd => {
                self.second_count += 1;
                report(format!("second count {}", self.second_count));
            }
            Message::DialogOk => {
                report("dialog ok");
                if let Some(dialog) = self.dialog {
                    cx.close(dialog);
                }
            }
            Message::PanelLaunch => {
                let Some(panel) = self.panel else {
                    return;
                };
                let Some(anchor) = cx.bounds(panel, "panel-launch") else {
                    report("error the launch button has no bounds");
                    return;
                };
                let size = Size::new(160.0, 60.0);
                let placement = if self.panel_bottom {
                    PopupPlacement::above(anchor, size)
                } else {
                    PopupPlacement::below(anchor, size)
                };
                self.panel_menu = Some(cx.open(PopupSettings::new(panel, placement)));
            }
            Message::PanelRun => {
                report("panel run");
                if let Some(menu) = self.panel_menu {
                    cx.close(menu);
                }
            }
            Message::OverlayEdited(value) => {
                report(format!("overlay text {value}"));
                self.overlay_text = value;
            }
            Message::OverlaySubmit => {
                report(format!("overlay submit {}", self.overlay_text));
                if let Some(overlay) = self.overlay {
                    cx.close(overlay);
                }
            }
            Message::LabInput(value) => {
                report(format!("lab input {value}"));
                self.lab_input = value;
            }
            Message::LabInputSubmit => report(format!("lab input submit {}", self.lab_input)),
            Message::LabArea(value) => {
                report(format!("lab area {}", value.replace('\n', "\\n")));
                self.lab_area = value;
            }
            Message::LabAreaSubmit => {
                report(format!(
                    "lab area submit {}",
                    self.lab_area.replace('\n', "\\n")
                ));
            }
            Message::LabRow(index) => report(format!("lab row {index}")),
            Message::LabCard(index) => report(format!("lab card {index}")),
        }
    }

    fn view(&self, window: WindowId) -> Element<Message> {
        if window == WindowId::MAIN {
            self.main_view()
        } else if Some(window) == self.second {
            vstack![
                text(format!("Second: {}", self.second_count)).name("second-count"),
                button("Add")
                    .primary()
                    .on_press(Message::SecondAdd)
                    .name("second-add"),
            ]
            .padding(24.0)
            .into()
        } else if Some(window) == self.dialog {
            vstack![
                text("A dialog"),
                button("OK").on_press(Message::DialogOk).name("dialog-ok"),
            ]
            .padding(16.0)
            .into()
        } else if Some(window) == self.resizable {
            self.lab_view()
        } else if Some(window) == self.menu {
            vstack![
                button("Copy")
                    .on_press(Message::MenuItem("Copy"))
                    .name("item-copy"),
                button("More")
                    .on_press(Message::OpenSubmenu)
                    .name("item-more"),
            ]
            .padding(8.0)
            .into()
        } else if Some(window) == self.submenu {
            vstack![
                button("Deep")
                    .on_press(Message::MenuItem("Deep"))
                    .name("item-deep"),
            ]
            .padding(8.0)
            .into()
        } else if Some(window) == self.panel {
            hstack![
                button("Launch")
                    .on_press(Message::PanelLaunch)
                    .name("panel-launch"),
                text("Panel").name("panel-label"),
            ]
            .padding(4.0)
            .spacing(8.0)
            .into()
        } else if Some(window) == self.panel_menu {
            vstack![button("Run").on_press(Message::PanelRun).name("panel-run")]
                .padding(8.0)
                .into()
        } else if Some(window) == self.overlay {
            vstack![
                text("Overlay").name("overlay-label"),
                text_input("Command", self.overlay_text.clone())
                    .on_input(Message::OverlayEdited)
                    .on_submit(Message::OverlaySubmit)
                    .name("overlay-input"),
            ]
            .padding(16.0)
            .spacing(8.0)
            .into()
        } else {
            text("Unknown window").into()
        }
    }

    fn event(&self, window: WindowId, event: &AppEvent) -> Option<Message> {
        let line = match event {
            AppEvent::Resized(size) => format!("{window} resized {} {}", size.width, size.height),
            AppEvent::Moved { x, y } => format!("{window} moved {x} {y}"),
            AppEvent::ScaleChanged(scale) => format!("{window} scale {scale}"),
            AppEvent::Focused(focused) => format!("{window} focused {focused}"),
            AppEvent::Maximized(maximized) => format!("{window} maximized {maximized}"),
            AppEvent::Fullscreen(fullscreen) if window == WindowId::MAIN => {
                return Some(Message::Fullscreen(*fullscreen));
            }
            AppEvent::Fullscreen(fullscreen) => format!("{window} fullscreen {fullscreen}"),
            AppEvent::Key(key)
                if key.modifiers.control || key.modifiers.alt || key.modifiers.logo =>
            {
                format!("key {window} modified {:?}", key.key)
            }
            AppEvent::Key(key) => return Some(Message::Key(window, key.key.clone())),
            AppEvent::Text(text) => format!("{window} unhandled text {text}"),
            AppEvent::Closed => return Some(Message::Closed(window)),
            other => format!("{window} event {other:?}"),
        };
        Some(Message::Report(line))
    }

    fn title(&self, window: WindowId) -> String {
        if window == WindowId::MAIN {
            if self.renamed { RENAMED } else { TITLE }.to_owned()
        } else if Some(window) == self.second {
            if self.second_renamed {
                "Second renamed"
            } else {
                "Second window"
            }
            .to_owned()
        } else {
            "Dialog".to_owned()
        }
    }

    fn icon(&self, window: WindowId) -> Option<Icon> {
        if window == WindowId::MAIN {
            Some(if self.blue_icon {
                Icon::image(solid(BLUE)).with_name("thornyui-test")
            } else {
                Icon::image(solid(RED))
            })
        } else if Some(window) == self.second {
            Some(Icon::named("utilities-terminal"))
        } else {
            None
        }
    }

    fn decorations(&self, window: WindowId, state: &WindowState) -> Decorations<Message> {
        if window != WindowId::MAIN {
            return Decorations::adaptive(state, title_bar());
        }
        let overflow = if matches!(self.mode, MainMode::SurfaceFit | MainMode::SurfaceOverflow) {
            Overflow::Auto
        } else {
            Overflow::Clip
        };
        match self.style {
            Style::Standard => Decorations::adaptive(state, title_bar()).overflow(overflow),
            Style::Custom => Decorations::client(
                title_bar()
                    .height(48.0)
                    .title("Custom bar")
                    .trailing(button("+").on_press(Message::Increment).name("bar-add")),
            ),
            Style::Frameless => Decorations::frameless(),
        }
    }

    fn theme(&self, window: WindowId) -> Theme {
        if Some(window) == self.second {
            themed(SECOND_FILL, Some(SECOND_ACCENT))
        } else if Some(window) == self.menu || Some(window) == self.submenu {
            themed(MENU_FILL, None)
        } else if Some(window) == self.panel || Some(window) == self.panel_menu {
            themed(PANEL_FILL, None)
        } else if Some(window) == self.overlay {
            themed(OVERLAY_FILL, None)
        } else if Some(window) == self.resizable {
            themed(RESIZE_FILL, None)
        } else {
            Theme::new(ThemeOptions {
                transparency: Transparency::Opaque,
                ..ThemeOptions::default()
            })
        }
    }

    fn close_requested(&mut self, window: WindowId) -> bool {
        report(format!("{window} close requested"));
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
    let settings = ToplevelSettings {
        size: Size::new(640.0, 400.0),
        app_id: Some(APP_ID.to_owned()),
        ..ToplevelSettings::default()
    };
    let mut options = thornyui_app::RunOptions::default();
    if std::env::var_os("THORNYUI_CAGE_SOFTWARE").is_some() {
        options.renderer = thornyui_app::Renderer::Software;
    }
    match thornyui_app::run_with(Demo::default(), settings, options) {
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

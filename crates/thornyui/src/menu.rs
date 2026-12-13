//! Context menus: a floating panel of actions, toggles and submenus whose rows light up under
//! the pointer or keyboard.
//!
//! This module describes, lays out and paints a menu; the application owns its surface, input
//! and actions. Size the panel with [`width`] and [`Layout::new`], hit test with
//! [`Layout::row_at`] and move the keyboard selection with [`Layout::step`]. Keep one [`Motion`]
//! per open menu, point it at the hovered or selected row with [`Motion::track`] every frame,
//! and [`paint`] the rows every frame while [`Motion::settle`] reports motion. [`surface`] draws
//! a plain panel under them; applications with their own material draw that instead.
//!
//! # Look
//!
//! Rows sit [`PADDING`] inside the panel on every side, and their corners run concentric with
//! the panel's: a row's radius is [`PANEL_RADIUS`] less the padding. Rows are compact: shorter
//! than the theme's controls, with slightly smaller text. A separator is a hairline with
//! [`SEPARATOR_SPACE`] above and below it. Leading icons are [`ICON`] logical pixels square and
//! outlined: 16-unit SVGs with 1-unit strokes and round caps and joins, like the submenu chevron
//! drawn here. A toggle ends in a switch like the library's switch control, a little smaller,
//! that shows its state either way. A destructive row lights up a deep, muted red rather than
//! the theme's pure destructive color, so it reads as serious without glaring.
//!
//! # Motion
//!
//! Rows fade and rise into place one after another as the menu opens. Each row fades its own
//! highlight in and out where it stands, so moving from row to row cross-fades instead of
//! sliding one highlight along. A held press darkens the row, the keyboard's row is outlined,
//! a lit submenu row's chevron leans toward the side the submenu opens on, and a toggle's knob
//! slides across when its state changes while the menu stays open. With reduced motion every
//! change is immediate.
use crate::{
    Glyphs, Icon, Rgba,
    anim::{Animated, Curve, Easing, Spring, Transition, lerp},
    color::rgba,
    controls::{drop_shadow, label, panel_surface},
    geometry::{Bounds, coordinate},
    images::Image,
    scene::{Quad, Scene},
    text::{FontWeight, TextSystem},
    theme::{LINE_HEIGHT, PANEL_RADIUS, TEXT_CAPTION, Theme},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Space between the panel's edge and its rows, on every side.
pub const PADDING: f32 = 4.0;
/// Space above and below a separator's hairline.
pub const SEPARATOR_SPACE: f32 = 3.0;
/// Side of a leading icon and a submenu chevron.
pub const ICON: f32 = 16.0;
/// Base text size of a row's label, slightly smaller than a control's.
const TEXT: f32 = 13.0;
/// Space between a row's edge and its content.
const ROW_INSET: f32 = 8.0;
/// Space between a row's icon, label and trailing mark.
const CONTENT_GAP: f32 = 8.0;
/// The weight of a row's detail text.
const DETAIL_WEIGHT: FontWeight = FontWeight::NORMAL;
/// A toggle's switch: its track and the knob inside it, two pixels smaller each way than the
/// library's switch control.
const SWITCH_WIDTH: f32 = 38.0;
const SWITCH_HEIGHT: f32 = 18.0;
const SWITCH_KNOB: f32 = 13.0;
/// Narrowest and widest panel at the default text size; both grow with the text size.
const MIN_WIDTH: u32 = 156;
const MAX_WIDTH: u32 = 320;
/// How far a lit row's chevron leans toward its submenu.
const NUDGE: f32 = 2.0;
/// How far a row rises while it fades in as the menu opens.
const ENTRY_RISE: f32 = 4.0;
/// How long one row takes to fade in, and how much later each row starts than the one above.
const ENTRY: Duration = Duration::from_millis(180);
const ENTRY_STAGGER: Duration = Duration::from_millis(16);
/// Rows past this many start together, so long menus don't trickle in.
const ENTRY_STAGGERED_ROWS: u32 = 6;
/// The highlight of a destructive row.
const DANGER: Rgba = rgba(0xc4_3e_3e_ff);
/// The darkening of a pressed destructive row.
const DANGER_PRESSED: Rgba = rgba(0x0000_0024);

const LIGHT_UP: Transition =
    Transition::timed(Duration::from_millis(90), Easing::Out(Curve::Cubic));
const LIGHT_DOWN: Transition =
    Transition::timed(Duration::from_millis(200), Easing::Out(Curve::Cubic));
const PRESS_DOWN: Transition =
    Transition::timed(Duration::from_millis(60), Easing::Out(Curve::Cubic));
const PRESS_UP: Transition = Transition::spring(Spring::from_response(0.24, 1.0));
const NUDGE_MOTION: Transition = Transition::spring(Spring::from_response(0.28, 0.9));
/// How a toggle's knob slides to its new state, as the library's switch control does.
const TOGGLE_MOTION: Transition =
    Transition::timed(Duration::from_millis(350), Easing::Out(Curve::Expo));

const CHEVRON_RIGHT: Icon = Icon::new(
    "menu-chevron-right",
    include_bytes!("../assets/glyphs/menu-chevron-right.svg"),
);
const CHEVRON_LEFT: Icon = Icon::new(
    "menu-chevron-left",
    include_bytes!("../assets/glyphs/menu-chevron-left.svg"),
);

/// The height of one selectable row under `theme`: shorter than a control, with room for the
/// label's line.
fn row_height(theme: &Theme) -> f32 {
    let compact = theme
        .control_height()
        .saturating_sub(6)
        .max(theme.line_height(TEXT) + 6);
    coordinate(compact)
}

/// What a row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Runs something and closes the menu.
    Action,
    /// Turns a setting on or off; a switch shows which.
    Toggle(bool),
    /// Opens another menu beside this one; a chevron points to it.
    Submenu,
    /// A hairline between groups of rows. It cannot be hovered or selected.
    Separator,
}

impl Kind {
    /// Whether the pointer and keyboard can land on the row.
    pub const fn is_selectable(self) -> bool {
        !matches!(self, Self::Separator)
    }

    /// The width of the mark at the row's end, if it has one.
    fn trailing(self) -> Option<f32> {
        match self {
            Self::Toggle(_) => Some(SWITCH_WIDTH),
            Self::Submenu => Some(ICON),
            Self::Action | Self::Separator => None,
        }
    }
}

/// What a row shows before its label.
#[derive(Clone, Debug, Default)]
pub enum Leading {
    /// Nothing; the label lines up with the labels of rows that have an icon.
    #[default]
    None,
    /// A monochrome icon in the menu's icon style.
    Icon(Icon),
    /// A full-color image, such as an application's icon.
    Image(Arc<Image>),
}

impl PartialEq for Leading {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::None, Self::None) => true,
            (Self::Icon(a), Self::Icon(b)) => a == b,
            (Self::Image(a), Self::Image(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Eq for Leading {}

impl From<Icon> for Leading {
    fn from(icon: Icon) -> Self {
        Self::Icon(icon)
    }
}

/// One row as drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item<'a> {
    /// What the row is.
    pub kind: Kind,
    /// Its text, already reduced to one line.
    pub label: &'a str,
    /// What it shows before the label.
    pub leading: Leading,
    /// Short secondary text at the row's end, such as a keyboard shortcut or a code; empty for
    /// none.
    pub detail: &'a str,
    /// Whether it cannot be undone, such as closing a window; its highlight turns the
    /// destructive color.
    pub destructive: bool,
}

impl<'a> Item<'a> {
    /// An action row.
    pub fn action(label: &'a str) -> Self {
        Self::new(Kind::Action, label)
    }

    /// A toggle row, switched on while `on`.
    pub fn toggle(label: &'a str, on: bool) -> Self {
        Self::new(Kind::Toggle(on), label)
    }

    /// A row that opens a submenu.
    pub fn submenu(label: &'a str) -> Self {
        Self::new(Kind::Submenu, label)
    }

    /// A separator.
    pub fn separator() -> Self {
        Self::new(Kind::Separator, "")
    }

    /// The same row showing `leading` before its label.
    #[must_use]
    pub fn leading(mut self, leading: impl Into<Leading>) -> Self {
        self.leading = leading.into();
        self
    }

    /// The same row with `detail` at its end.
    #[must_use]
    pub fn detail(mut self, detail: &'a str) -> Self {
        self.detail = detail;
        self
    }

    /// The same row marked destructive.
    #[must_use]
    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    fn new(kind: Kind, label: &'a str) -> Self {
        Self {
            kind,
            label,
            leading: Leading::None,
            detail: "",
            destructive: false,
        }
    }
}

/// The panel width that fits every label of `items` at `theme`'s text size, without cutting any
/// short until the widest allowed panel.
pub fn width(theme: &Theme, text: &mut TextSystem, items: &[Item<'_>]) -> u32 {
    let size = theme.text(TEXT);
    let detail_size = theme.text(TEXT_CAPTION);
    let widest = items
        .iter()
        .filter(|item| item.kind.is_selectable())
        .map(|item| {
            let label = text.measure(item.label, size, FontWeight::MEDIUM);
            if item.detail.is_empty() {
                label
            } else {
                label + CONTENT_GAP * 2.0 + text.measure(item.detail, detail_size, DETAIL_WEIGHT)
            }
        })
        .fold(0.0_f32, f32::max);
    let leading = if items.iter().any(|item| item.leading != Leading::None) {
        ICON + CONTENT_GAP
    } else {
        0.0
    };
    let trailing = items
        .iter()
        .filter_map(|item| item.kind.trailing())
        .fold(None, |widest: Option<f32>, width| {
            Some(widest.map_or(width, |w| w.max(width)))
        })
        .map_or(0.0, |width| CONTENT_GAP + width);
    let natural = PADDING * 2.0 + ROW_INSET * 2.0 + leading + widest.ceil() + trailing;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "label widths are positive and far below u32::MAX"
    )]
    let natural = natural.ceil() as u32;
    natural.clamp(theme.scaled_width(MIN_WIDTH), theme.scaled_width(MAX_WIDTH))
}

/// Where each row of a menu sits in its panel, and which of them show.
///
/// Rows are panel-local. A menu taller than its allowed height scrolls by whole rows, so a row
/// either shows entirely or not at all.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    kinds: Vec<Kind>,
    /// Each row's place with the menu scrolled to the top.
    rows: Vec<Bounds>,
    width: u32,
    height: u32,
    scroll: usize,
}

impl Layout {
    /// The layout of rows of `kinds` on a panel `width` wide, at most `max_height` tall,
    /// scrolled so row `scroll` is the first shown, or as near as the rows allow.
    pub fn new(
        theme: &Theme,
        kinds: impl IntoIterator<Item = Kind>,
        width: u32,
        max_height: u32,
        scroll: usize,
    ) -> Self {
        let kinds: Vec<Kind> = kinds.into_iter().collect();
        let row_height = row_height(theme);
        let row_width = (coordinate(width) - PADDING * 2.0).max(0.0);
        let mut y = PADDING;
        let rows = kinds
            .iter()
            .map(|kind| {
                let height = match kind {
                    Kind::Separator => SEPARATOR_SPACE * 2.0 + 1.0,
                    _ => row_height,
                };
                let row = Bounds::new(PADDING, y, row_width, height);
                y += height;
                row
            })
            .collect();
        let natural = layout_pixels(y + PADDING);
        let mut layout = Self {
            kinds,
            rows,
            width,
            height: natural.min(max_height.max(1)),
            scroll: 0,
        };
        layout.scroll = scroll.min(layout.max_scroll());
        layout
    }

    /// The panel's size in logical pixels.
    pub const fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The first row shown.
    pub const fn scroll(&self) -> usize {
        self.scroll
    }

    /// How many rows there are.
    pub fn len(&self) -> usize {
        self.kinds.len()
    }

    /// Whether the menu has no rows.
    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty()
    }

    /// The area rows show in: the panel less its padding.
    fn viewport(&self) -> Bounds {
        Bounds::new(
            PADDING,
            PADDING,
            (coordinate(self.width) - PADDING * 2.0).max(0.0),
            (coordinate(self.height) - PADDING * 2.0).max(0.0),
        )
    }

    /// How far the rows move up when the menu is scrolled to `scroll`.
    fn offset(&self, scroll: usize) -> f32 {
        self.rows.get(scroll).map_or(0.0, |row| row.y - PADDING)
    }

    /// The largest scroll that still fills the panel: the last rows show at its bottom.
    pub fn max_scroll(&self) -> usize {
        let viewport = self.viewport();
        let Some(last) = self.rows.last() else {
            return 0;
        };
        (0..self.rows.len())
            .find(|&scroll| last.bottom() - self.offset(scroll) <= viewport.bottom() + 0.5)
            .unwrap_or(self.rows.len() - 1)
    }

    /// Row `index`'s place in the panel, or `None` when it is scrolled out of view or missing.
    pub fn row(&self, index: usize) -> Option<Bounds> {
        let viewport = self.viewport();
        let offset = self.offset(self.scroll);
        let row = self.rows.get(index)?;
        let shown = Bounds::new(row.x, row.y - offset, row.width, row.height);
        (index >= self.scroll && shown.bottom() <= viewport.bottom() + 0.5).then_some(shown)
    }

    /// The selectable row at panel-local `(x, y)`, if any.
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        (self.scroll..self.rows.len()).find(|&index| {
            self.kinds[index].is_selectable()
                && self.row(index).is_some_and(|row| row.contains(x, y))
        })
    }

    /// The rows shown, first to last, with their places in the panel.
    pub fn visible(&self) -> impl Iterator<Item = (usize, Bounds)> + '_ {
        (self.scroll..self.rows.len()).map_while(|index| Some((index, self.row(index)?)))
    }

    /// The selectable row `delta` steps from `from`, skipping separators and stopping at the
    /// ends; from no row, a step forward lands on the first and a step back on the last.
    pub fn step(&self, from: Option<usize>, delta: isize) -> Option<usize> {
        let selectable: Vec<usize> = (0..self.kinds.len())
            .filter(|&index| self.kinds[index].is_selectable())
            .collect();
        let last = selectable.len().checked_sub(1)?;
        let position = match from.and_then(|from| selectable.iter().position(|&i| i == from)) {
            Some(position) => position.saturating_add_signed(delta).min(last),
            None if delta < 0 => last,
            None => 0,
        };
        Some(selectable[position])
    }

    /// The first selectable row, or the last with `last`.
    pub fn edge(&self, last: bool) -> Option<usize> {
        self.step(None, if last { -1 } else { 1 })
    }

    /// The scroll that shows row `index` with the least movement from the current one.
    pub fn revealing(&self, index: usize) -> usize {
        if index < self.scroll {
            return index;
        }
        let viewport = self.viewport();
        let Some(row) = self.rows.get(index) else {
            return self.scroll;
        };
        (self.scroll..=index)
            .find(|&scroll| row.bottom() - self.offset(scroll) <= viewport.bottom() + 0.5)
            .unwrap_or(index)
            .min(self.max_scroll())
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "menu heights are positive and far below u32::MAX"
)]
fn layout_pixels(length: f32) -> u32 {
    length.max(0.0).ceil() as u32
}

/// The motion of one open menu: its rows' entrance, and each row's highlight, press, outline,
/// chevron and switch.
#[derive(Clone, Debug)]
pub struct Motion {
    opened: Instant,
    reduced: bool,
    target: Option<usize>,
    keyboard: bool,
    pressed: bool,
    rows: Vec<RowMotion>,
}

/// What moves in one row.
#[derive(Clone, Debug, Default)]
struct RowMotion {
    /// The highlight, from 0 dark to 1 lit.
    lit: Animated<f32>,
    /// The darkening of a held press.
    press: Animated<f32>,
    /// The keyboard's outline.
    outline: Animated<f32>,
    /// How far the submenu chevron leans, from 0 to 1.
    nudge: Animated<f32>,
    /// The switch's knob, from 0 off to 1 on; `None` until the row first shows a toggle.
    on: Option<Animated<f32>>,
}

impl RowMotion {
    fn values(&mut self) -> impl Iterator<Item = &mut Animated<f32>> {
        [
            &mut self.lit,
            &mut self.press,
            &mut self.outline,
            &mut self.nudge,
        ]
        .into_iter()
        .chain(self.on.as_mut())
    }
}

/// How one row draws in one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct RowLevels {
    lit: f32,
    press: f32,
    outline: f32,
    nudge: f32,
    /// The switch's knob, if the row has shown a toggle.
    on: Option<f32>,
}

impl Motion {
    /// The motion of a menu that opens at `now`; with `reduced_motion`, nothing moves.
    pub fn new(now: Instant, reduced_motion: bool) -> Self {
        Self {
            opened: now,
            reduced: reduced_motion,
            target: None,
            keyboard: false,
            pressed: false,
            rows: Vec::new(),
        }
    }

    /// The row lit, if any.
    pub const fn target(&self) -> Option<usize> {
        self.target
    }

    /// Lights row `target` of `layout` and lets every other row fade out; `None` lights none.
    ///
    /// Call it every frame with the current row and layout: the same row leaves its motion
    /// running, and a toggle whose state changed in the layout slides its knob over. `keyboard`
    /// says the keyboard moved to the row last, which outlines it for keyboard users.
    pub fn track(&mut self, layout: &Layout, target: Option<usize>, keyboard: bool, now: Instant) {
        let target = target.filter(|&index| layout.row(index).is_some());
        self.target = target;
        self.keyboard = keyboard;
        self.rows.resize_with(layout.len(), RowMotion::default);
        let (reduced, pressed) = (self.reduced, self.pressed);
        for (index, (row, kind)) in self.rows.iter_mut().zip(&layout.kinds).enumerate() {
            let lit = target == Some(index);
            let light = if lit { &LIGHT_UP } else { &LIGHT_DOWN };
            move_to(&mut row.lit, level(lit), light, reduced, now);
            let press = if lit && pressed {
                &PRESS_DOWN
            } else {
                &PRESS_UP
            };
            move_to(&mut row.press, level(lit && pressed), press, reduced, now);
            move_to(
                &mut row.outline,
                level(lit && keyboard),
                &LIGHT_UP,
                reduced,
                now,
            );
            let leaning = lit && *kind == Kind::Submenu;
            move_to(&mut row.nudge, level(leaning), &NUDGE_MOTION, reduced, now);
            if let Kind::Toggle(on) = *kind {
                match &mut row.on {
                    Some(knob) => move_to(knob, level(on), &TOGGLE_MOTION, reduced, now),
                    None => row.on = Some(Animated::new(level(on))),
                }
            }
        }
    }

    /// Darkens the lit row while the pointer holds it down.
    pub fn set_pressed(&mut self, pressed: bool, now: Instant) {
        self.pressed = pressed;
        let reduced = self.reduced;
        if let Some(row) = self.target.and_then(|index| self.rows.get_mut(index)) {
            let transition = if pressed { &PRESS_DOWN } else { &PRESS_UP };
            move_to(&mut row.press, level(pressed), transition, reduced, now);
        }
    }

    /// Drops finished motion; returns whether anything is still moving at `now`.
    pub fn settle(&mut self, now: Instant) -> bool {
        let mut active = false;
        for row in &mut self.rows {
            for value in row.values() {
                active |= value.settle(now);
            }
        }
        let entrance = ENTRY + ENTRY_STAGGER * ENTRY_STAGGERED_ROWS;
        active || (!self.reduced && now.saturating_duration_since(self.opened) < entrance)
    }

    /// Row `index`'s entrance at `now`: its opacity and how far below its place it still is.
    fn entry(&self, index: usize, now: Instant) -> (f32, f32) {
        if self.reduced {
            return (1.0, 0.0);
        }
        let order = u32::try_from(index)
            .unwrap_or(u32::MAX)
            .min(ENTRY_STAGGERED_ROWS);
        let elapsed = now
            .saturating_duration_since(self.opened)
            .saturating_sub(ENTRY_STAGGER * order);
        let progress = (elapsed.as_secs_f32() / ENTRY.as_secs_f32()).clamp(0.0, 1.0);
        let eased = Easing::Out(Curve::Cubic).apply(progress);
        (eased, (1.0 - eased) * ENTRY_RISE)
    }

    /// Row `index`'s levels at `now`; a row never tracked is dark.
    fn levels(&self, index: usize, now: Instant) -> RowLevels {
        self.rows
            .get(index)
            .map_or_else(RowLevels::default, |row| RowLevels {
                lit: row.lit.value(now).clamp(0.0, 1.0),
                press: row.press.value(now).clamp(0.0, 1.0),
                outline: row.outline.value(now).clamp(0.0, 1.0),
                nudge: row.nudge.value(now),
                on: row.on.as_ref().map(|knob| knob.value(now)),
            })
    }
}

fn level(on: bool) -> f32 {
    f32::from(u8::from(on))
}

/// Moves `value` toward `target` along `transition`, or straight there with `reduced` motion.
fn move_to(
    value: &mut Animated<f32>,
    target: f32,
    transition: &Transition,
    reduced: bool,
    now: Instant,
) {
    if reduced {
        value.snap(target);
    } else {
        value.animate_to(target, transition, now);
    }
}

/// A plain menu panel at `panel`: a soft shadow and the theme's menu fill inside a hairline.
pub fn surface(scene: &mut Scene, theme: &Theme, panel: impl Into<Bounds>) {
    let panel = panel.into();
    drop_shadow(scene, panel, coordinate(PANEL_RADIUS), 16.0);
    panel_surface(scene, panel, theme, theme.menu_fill, PANEL_RADIUS);
}

/// What [`paint`] draws besides the rows themselves.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    /// The panel's top-left corner in the scene; the layout's rows are relative to it.
    pub origin: (f32, f32),
    /// Where the rows go and which show.
    pub layout: &'a Layout,
    /// The menu's motion.
    pub motion: &'a Motion,
    /// The frame's time.
    pub now: Instant,
}

/// Paints `items`, laid out by `frame.layout`, each with its own highlight.
///
/// Draw the panel first. Rows past the end of `items` are left empty.
pub fn paint(
    scene: &mut Scene,
    text: &mut TextSystem,
    glyphs: &mut Glyphs,
    theme: &Theme,
    items: &[Item<'_>],
    frame: Frame<'_>,
) {
    let Frame {
        origin: (ox, oy),
        layout,
        motion,
        now,
    } = frame;
    let leading_column = items.iter().any(|item| item.leading != Leading::None);
    let rtl = theme.is_rtl();
    let viewport = layout.viewport();
    scene.push_clip(Bounds::new(
        ox + viewport.x,
        oy + viewport.y,
        viewport.width,
        viewport.height,
    ));
    for (index, local) in layout.visible() {
        let Some(item) = items.get(index) else {
            break;
        };
        let (opacity, rise) = motion.entry(index, now);
        if opacity <= 0.0 {
            continue;
        }
        let row = Bounds::new(ox + local.x, oy + local.y + rise, local.width, local.height);
        let grouped = opacity < 1.0;
        if grouped {
            scene.push_opacity(opacity);
        }
        if item.kind == Kind::Separator {
            let line = Bounds::new(
                row.x + ROW_INSET,
                row.y + SEPARATOR_SPACE,
                (row.width - ROW_INSET * 2.0).max(0.0),
                1.0,
            );
            scene.fill(line, theme.outline);
        } else {
            let levels = motion.levels(index, now);
            paint_highlight(scene, theme, item, row, levels);
            paint_row(
                scene,
                text,
                glyphs,
                theme,
                item,
                row,
                RowLook {
                    leading_column,
                    rtl,
                    levels,
                },
            );
        }
        if grouped {
            scene.pop_opacity();
        }
    }
    scene.pop_clip();
}

/// How one row draws in this frame.
#[derive(Clone, Copy)]
struct RowLook {
    leading_column: bool,
    rtl: bool,
    levels: RowLevels,
}

/// `row`'s highlight, press and keyboard outline at `levels`.
fn paint_highlight(
    scene: &mut Scene,
    theme: &Theme,
    item: &Item<'_>,
    row: Bounds,
    levels: RowLevels,
) {
    let RowLevels {
        lit,
        press,
        outline,
        ..
    } = levels;
    if lit <= 0.0 {
        return;
    }
    let radius = coordinate(PANEL_RADIUS) - PADDING;
    let (fill, pressed) = if item.destructive {
        (DANGER, DANGER_PRESSED)
    } else {
        (theme.hover, theme.pressed)
    };
    scene.quad(Quad::filled(row, faded(fill, lit)).rounded(radius));
    if press > 0.0 {
        scene.quad(Quad::filled(row, faded(pressed, press * lit)).rounded(radius));
    }
    if outline > 0.0 {
        scene.quad(
            Quad::filled(row, Rgba::TRANSPARENT)
                .border(1.0, faded(theme.focus, outline))
                .rounded(radius),
        );
    }
}

fn paint_row(
    scene: &mut Scene,
    text: &mut TextSystem,
    glyphs: &mut Glyphs,
    theme: &Theme,
    item: &Item<'_>,
    row: Bounds,
    look: RowLook,
) {
    let lit = look.levels.lit;
    let on_danger = if item.destructive { lit } else { 0.0 };
    let white = rgba(0xffff_ffff);
    let label_color = lerp(theme.text_primary, white, on_danger);
    let icon_color = lerp(
        lerp(theme.text_secondary, theme.text_primary, lit),
        white,
        on_danger,
    );
    let mut start = row.x + ROW_INSET;
    let mut end = row.right() - ROW_INSET;
    // Slots at the inline start take from `start`, at the inline end from `end`.
    let mut take = |from_start: bool, width: f32| {
        if from_start == look.rtl {
            end -= width;
            let slot = Bounds::new(end, row.y, width, row.height);
            end -= CONTENT_GAP;
            slot
        } else {
            let slot = Bounds::new(start, row.y, width, row.height);
            start += width + CONTENT_GAP;
            slot
        }
    };
    if look.leading_column {
        let slot = take(true, ICON);
        match &item.leading {
            Leading::None => {}
            Leading::Icon(icon) => draw_icon(scene, glyphs, *icon, slot, icon_color),
            Leading::Image(image) => {
                scene.image(centered(slot, ICON), image, 1.0);
            }
        }
    }
    match item.kind {
        Kind::Submenu => {
            let slot = take(false, ICON);
            let nudge = look.levels.nudge * NUDGE;
            let (icon, lean) = if look.rtl {
                (CHEVRON_LEFT, -nudge)
            } else {
                (CHEVRON_RIGHT, nudge)
            };
            let slot = Bounds::new(slot.x + lean, slot.y, slot.width, slot.height);
            draw_icon(scene, glyphs, icon, slot, icon_color);
        }
        Kind::Toggle(on) => {
            let slot = take(false, SWITCH_WIDTH);
            let knob = look.levels.on.unwrap_or(level(on));
            paint_switch(scene, theme, slot, knob, look.rtl);
        }
        Kind::Action | Kind::Separator => {}
    }
    if !item.detail.is_empty() {
        let size = theme.text(TEXT_CAPTION);
        let width = text.measure(item.detail, size, DETAIL_WEIGHT).ceil();
        let slot = take(false, width);
        let shaped = text.shape(item.detail, size, DETAIL_WEIGHT, scene.scale());
        let y = slot.y + (slot.height - size * LINE_HEIGHT) / 2.0;
        let color = lerp(theme.text_secondary, white, on_danger);
        scene.text(&shaped, slot.right() - shaped.width(), y, color);
    }
    let label_bounds = Bounds::new(start, row.y, (end - start).max(0.0), row.height);
    label(
        scene,
        text,
        theme,
        label_bounds,
        item.label,
        TEXT,
        label_color,
    );
}

/// A toggle's switch, centred in `slot` with its knob `on` of the way from off to on: the
/// control fill while off, filling with the accent as the knob slides to the end.
fn paint_switch(scene: &mut Scene, theme: &Theme, slot: Bounds, on: f32, rtl: bool) {
    let track = Bounds::new(
        slot.x + (slot.width - SWITCH_WIDTH) / 2.0,
        slot.y + (slot.height - SWITCH_HEIGHT) / 2.0,
        SWITCH_WIDTH,
        SWITCH_HEIGHT,
    );
    let round = SWITCH_HEIGHT / 2.0;
    let shown = on.clamp(0.0, 1.0);
    if shown < 1.0 {
        scene.quad(Quad::filled(track, theme.control_fill).rounded(round));
    }
    if shown > 0.0 {
        scene.quad(Quad::filled(track, faded(theme.accent, shown)).rounded(round));
    }
    // The knob sits at the end edge when on, which is the left in right-to-left text.
    let inset = (SWITCH_HEIGHT - SWITCH_KNOB) / 2.0;
    let travel = SWITCH_WIDTH - 2.0 * inset - SWITCH_KNOB;
    let knob_x = if rtl {
        track.right() - inset - SWITCH_KNOB - travel * on
    } else {
        track.x + inset + travel * on
    };
    let knob = Bounds::new(knob_x, track.y + inset, SWITCH_KNOB, SWITCH_KNOB);
    let color = lerp(theme.knob_off, theme.knob, shown);
    scene.quad(Quad::filled(knob, color).rounded(SWITCH_KNOB / 2.0));
}

fn draw_icon(scene: &mut Scene, glyphs: &mut Glyphs, icon: Icon, slot: Bounds, color: Rgba) {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "icons are small and scale factors positive"
    )]
    let physical = (ICON * scene.scale()).ceil() as u32;
    if let Some(mask) = glyphs.icon(icon, physical.max(1)) {
        scene.mask(centered(slot, ICON), &mask, color);
    }
}

fn centered(slot: Bounds, side: f32) -> Bounds {
    Bounds::new(
        slot.x + (slot.width - side) / 2.0,
        slot.y + (slot.height - side) / 2.0,
        side,
        side,
    )
}

fn faded(mut color: Rgba, level: f32) -> Rgba {
    color.alpha *= level.clamp(0.0, 1.0);
    color
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ThemeOptions, scene::Primitive};

    fn theme() -> Theme {
        Theme::new(ThemeOptions::default())
    }

    fn kinds() -> Vec<Kind> {
        vec![
            Kind::Action,
            Kind::Toggle(true),
            Kind::Separator,
            Kind::Submenu,
            Kind::Action,
        ]
    }

    #[test]
    fn rows_stack_inside_an_even_padding_and_separators_are_thin() {
        let theme = theme();
        let row = row_height(&theme);
        assert!(row < coordinate(theme.control_height()), "rows are compact");
        let layout = Layout::new(&theme, kinds(), 200, 1000, 0);
        let separator = SEPARATOR_SPACE * 2.0 + 1.0;
        let natural = PADDING * 2.0 + row * 4.0 + separator;
        assert_eq!(layout.size(), (200, layout_pixels(natural)));
        let first = layout.row(0).expect("first row shows");
        assert_eq!(
            (first.x, first.y, first.width, first.height),
            (PADDING, PADDING, 200.0 - PADDING * 2.0, row)
        );
        let third = layout.row(2).expect("separator shows");
        assert!((third.height - separator).abs() < f32::EPSILON);
        let last = layout.row(4).expect("last row shows");
        assert!((coordinate(layout.size().1) - last.bottom() - PADDING).abs() < 1.0);
    }

    #[test]
    fn hit_tests_and_steps_skip_separators() {
        let theme = theme();
        let layout = Layout::new(&theme, kinds(), 200, 1000, 0);
        let separator = layout.row(2).expect("separator");
        assert_eq!(
            layout.row_at(50.0, separator.y + separator.height / 2.0),
            None
        );
        let second = layout.row(1).expect("second row");
        assert_eq!(layout.row_at(50.0, second.y + 1.0), Some(1));
        assert_eq!(
            layout.row_at(1.0, second.y + 1.0),
            None,
            "padding is no row"
        );
        assert_eq!(layout.step(Some(1), 1), Some(3));
        assert_eq!(layout.step(Some(3), -1), Some(1));
        assert_eq!(layout.step(Some(4), 1), Some(4), "stops at the end");
        assert_eq!(layout.step(None, 1), Some(0));
        assert_eq!(layout.step(None, -1), Some(4));
        assert_eq!(layout.edge(true), Some(4));
        let empty = Layout::new(&theme, [Kind::Separator], 200, 1000, 0);
        assert_eq!(empty.step(None, 1), None);
    }

    #[test]
    fn tall_menus_scroll_by_whole_rows_and_reveal_the_selection() {
        let theme = theme();
        let row = layout_pixels(row_height(&theme));
        let height = row * 3 + 10;
        let layout = Layout::new(&theme, vec![Kind::Action; 10], 200, height, 0);
        assert_eq!(layout.size().1, height);
        assert_eq!(layout.visible().count(), 3);
        assert_eq!(layout.max_scroll(), 7);
        assert_eq!(layout.row(3), None);
        assert_eq!(layout.revealing(5), 3);
        assert_eq!(layout.revealing(1), 0);
        let scrolled = Layout::new(&theme, vec![Kind::Action; 10], 200, height, 3);
        assert_eq!(
            scrolled.row(3).map(|row| row.y),
            Some(PADDING),
            "the first row shown sits at the top"
        );
        assert_eq!(scrolled.revealing(1), 1);
        let clamped = Layout::new(&theme, vec![Kind::Action; 10], 200, height, 99);
        assert_eq!(clamped.scroll(), 7);
    }

    #[test]
    fn the_panel_fits_the_widest_label_within_bounds() {
        let theme = theme();
        let mut text = TextSystem::bundled_only();
        let short = [Item::action("Open")];
        assert_eq!(width(&theme, &mut text, &short), MIN_WIDTH);
        let long = [Item::action(
            "A label so long that no menu should ever grow to fit all of it on one line",
        )];
        assert_eq!(width(&theme, &mut text, &long), MAX_WIDTH);
        let medium = [Item::toggle("Unpin from taskbar", false)];
        let with_icon = [Item::toggle("Unpin from taskbar", false).leading(CHEVRON_RIGHT)];
        let plain = width(&theme, &mut text, &medium);
        assert!(plain > MIN_WIDTH && plain < MAX_WIDTH, "{plain}");
        assert_eq!(
            width(&theme, &mut text, &with_icon),
            plain + layout_pixels(ICON + CONTENT_GAP).min(MAX_WIDTH - plain)
        );
    }

    #[test]
    fn each_row_fades_its_own_highlight_in_and_out() {
        let theme = theme();
        let layout = Layout::new(&theme, kinds(), 200, 1000, 0);
        let start = Instant::now();
        let mut motion = Motion::new(start, false);
        motion.track(&layout, Some(0), false, start);
        let lit = start + Duration::from_millis(300);
        motion.track(&layout, Some(0), false, lit);
        assert!((motion.levels(0, lit).lit - 1.0).abs() < 0.01);
        motion.track(&layout, Some(3), true, lit);
        let midway = lit + Duration::from_millis(40);
        let (left, arriving) = (motion.levels(0, midway), motion.levels(3, midway));
        assert!(left.lit > 0.0 && left.lit < 1.0, "{left:?}");
        assert!(arriving.lit > 0.0 && arriving.lit < 1.0, "{arriving:?}");
        assert!(motion.levels(1, midway).lit.abs() < f32::EPSILON);
        let settled = lit + Duration::from_millis(900);
        assert!(!motion.settle(settled));
        let rest = motion.levels(3, settled);
        assert!((rest.lit - 1.0).abs() < 0.01 && (rest.outline - 1.0).abs() < 0.01);
        assert!((rest.nudge - 1.0).abs() < 0.01, "the chevron leans");
        assert!(motion.levels(0, settled).lit.abs() < 0.01);
        motion.track(&layout, None, false, settled);
        assert!(motion.settle(settled + Duration::from_millis(50)));
        assert!(motion.levels(3, settled + Duration::from_millis(400)).lit <= 0.0);
    }

    #[test]
    fn a_press_darkens_only_the_lit_row() {
        let theme = theme();
        let layout = Layout::new(&theme, kinds(), 200, 1000, 0);
        let start = Instant::now();
        let mut motion = Motion::new(start, true);
        motion.track(&layout, Some(1), false, start);
        motion.set_pressed(true, start);
        assert!((motion.levels(1, start).press - 1.0).abs() < f32::EPSILON);
        motion.track(&layout, Some(3), false, start);
        assert!(motion.levels(1, start).press.abs() < f32::EPSILON);
        assert!((motion.levels(3, start).press - 1.0).abs() < f32::EPSILON);
        motion.set_pressed(false, start);
        assert!(motion.levels(3, start).press.abs() < f32::EPSILON);
    }

    #[test]
    fn a_toggled_switch_slides_its_knob_across() {
        let theme = theme();
        let off = Layout::new(&theme, [Kind::Toggle(false)], 200, 1000, 0);
        let on = Layout::new(&theme, [Kind::Toggle(true)], 200, 1000, 0);
        let start = Instant::now();
        let mut motion = Motion::new(start, false);
        motion.track(&off, Some(0), false, start);
        assert_eq!(motion.levels(0, start).on, Some(0.0), "starts in place");
        let flipped = start + Duration::from_millis(500);
        motion.track(&on, Some(0), false, flipped);
        let knob = motion.levels(0, flipped + Duration::from_millis(60)).on;
        assert!(
            knob.is_some_and(|knob| knob > 0.0 && knob < 1.0),
            "{knob:?}"
        );
        let knob = motion.levels(0, flipped + Duration::from_secs(1)).on;
        assert!(
            knob.is_some_and(|knob| (knob - 1.0).abs() < 0.01),
            "{knob:?}"
        );
    }

    #[test]
    fn rows_enter_in_order_and_reduced_motion_is_still() {
        let start = Instant::now();
        let motion = Motion::new(start, false);
        let early = start + Duration::from_millis(40);
        let (first, first_rise) = motion.entry(0, early);
        let (third, _) = motion.entry(2, early);
        assert!(first > third && first_rise > 0.0);
        assert_eq!(motion.entry(5, start + Duration::from_secs(1)), (1.0, 0.0));
        let still = Motion::new(start, true);
        assert_eq!(still.entry(3, start), (1.0, 0.0));
        let mut still = still;
        assert!(!still.settle(start));
    }

    #[test]
    fn painting_lights_the_row_under_its_content() {
        let theme = theme();
        let mut text = TextSystem::bundled_only();
        let mut glyphs = Glyphs::new();
        let mut scene = Scene::new(1.0);
        let items = [
            Item::action("Open").leading(CHEVRON_RIGHT),
            Item::separator(),
            Item::toggle("Compact", true),
            Item::submenu("More"),
        ];
        let layout = Layout::new(&theme, items.iter().map(|item| item.kind), 200, 1000, 0);
        let start = Instant::now();
        let mut motion = Motion::new(start, true);
        motion.track(&layout, Some(2), false, start);
        paint(
            &mut scene,
            &mut text,
            &mut glyphs,
            &theme,
            &items,
            Frame {
                origin: (10.0, 20.0),
                layout: &layout,
                motion: &motion,
                now: start,
            },
        );
        let row = layout.row(2).expect("row");
        let quads: Vec<_> = scene
            .primitives()
            .iter()
            .filter_map(|primitive| match primitive {
                Primitive::Quad { quad, .. } => Some(quad),
                _ => None,
            })
            .collect();
        let highlight = quads
            .iter()
            .position(|quad| quad.fill == theme.hover)
            .expect("the lit row has a highlight");
        assert!((quads[highlight].bounds.y - (20.0 + row.y)).abs() < f32::EPSILON);
        let track = quads
            .iter()
            .position(|quad| quad.fill == theme.accent)
            .expect("the switch is on");
        assert!(track > highlight, "the switch draws over the highlight");
        assert!(
            (quads[track].bounds.width - SWITCH_WIDTH).abs() < f32::EPSILON
                && (quads[track].bounds.height - SWITCH_HEIGHT).abs() < f32::EPSILON
        );
        let masks = scene
            .primitives()
            .iter()
            .filter(|primitive| matches!(primitive, Primitive::Mask { .. }))
            .count();
        assert!(masks > 3, "icons, chevrons and text draw as masks");
    }
}

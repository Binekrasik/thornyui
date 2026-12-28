# ThornyUI

ThornyUI is a Rust library for drawing shell interfaces with wgpu. It provides
controls, panel materials, typography, glyphs, icon decoding, and analytic drop shadows.

Its look is flat and quiet, after the macOS, Fluent and libadwaita families:
panels are a deep neutral tint with a hairline outline, controls are solid
tiles with rounded corners that brighten under the pointer and keyboard focus
and dim while pressed, without shadows, gradients or focus rings, and the
accent (`#415AD9` by default) marks only what is on, chosen or primary. Text is
set in Instrument Sans: medium for labels and body text, semibold for headings
and buttons. `FontFamily::Monospace` sets text in the system's monospace
typeface instead, with ligatures off, for code and plain text. Light and
high-contrast schemes follow the same shapes.

Controls paint into a `Scene`, a display list of boxes (per-corner radii,
borders and linear gradients), soft shadows, glows, images, icons and text, clipped
to rounded rectangles and faded in opacity groups, which blend what they hold
as one picture, as CSS `opacity` does.

A scene puts boxes, outlines and clips on whole physical pixels, so they are
crisp at fractional scales such as 1.2x too, where a hairline is one pixel
everywhere. `Scene::gliding` leaves that out for shapes while they move.
Corners are halfway between a circle and a squircle, described in
`thornyui::shape` for compositors that cut windows or blur to the same shape.

`Renderer` draws a scene into any wgpu texture, such as
a window surface's current frame. `Headless` owns its own device and returns
frames as images, so it works with no window or display. `software::render`
draws the same scene with the CPU, for machines without a working graphics
device. Both blend colors as sRGB values and agree to within a few levels.
`software::damage` finds the pixels two scenes draw differently, and
`software::render_region` redraws only those.

`thornyui::anim` holds what animations are made of, evaluated in closed form
from their start so motion is the same at any frame rate:

- `Easing`: the CSS curves (`cubic-bezier()`, `steps()`, `linear()` stops and
  the named `ease` curves) and the in, out and in-out families from sine to
  elastic and bounce.
- `Spring`: a damped spring, described by its physical constants or by
  response and damping ratio. It keeps the velocity it is handed.
- `Transition`: instant, timed with an easing, or on a spring, after an
  optional delay.
- `Animated<T>`: a value moving toward its target. A new target never makes it
  jump: timed motion blends additively and springs keep their velocity, and
  motion in flight carries on while something else, such as a finger, moves
  the target directly. Numbers, points, `Bounds`, `Corners` and `Rgba`
  (blended premultiplied) animate, and so does any type that implements
  `Animatable`.
- `Keyframes<T>`: a timeline through several values with iterations and
  directions, as CSS `@keyframes`, sampled by time or by a progress such as a
  scroll position.

wgpu draws with Vulkan or OpenGL ES by default; the `metal` and `dx12`
features add the other backends.

The workspace holds three crates and the examples:

- [`crates/thornyui`](crates/thornyui): the renderer, controls and styling.
- [`crates/thornyui-widgets`](crates/thornyui-widgets): retained widgets,
  layout, input routing and window decorations, independent of any window
  system.
- [`crates/thornyui-app`](crates/thornyui-app): windowed Wayland applications
  built on `thornyui-widgets`.
- [`examples`](examples): example programs for the crates. Run one from the
  workspace root with `cargo run --example <name>`.

```toml
[dependencies]
thornyui = { path = "../thornyui/crates/thornyui" }
```

ThornyUI re-exports `wgpu`. Use the re-export so that the application and the
library share one version.

Each frame, an application:

1. Keeps one `TextSystem`, `Glyphs` cache, and `Renderer` (or `Headless`).
2. Builds a `Theme` from `ThemeOptions`: dark or light, optionally high
   contrast, with an accent color and text size.
3. Lays out `Rect`s and paints controls into a `Scene` at the window's scale,
   passing each control's hover, selection, and focus as a `ControlState`.
4. Renders the scene with `Renderer::render` or `Headless::render`.

The application owns its windows, layout, and input. It hit tests pointer
events with `Rect::contains`.

`cargo run --example headless -- out.png` renders a sample Start panel
offscreen and writes the result to `out.png`.

## Widgets

The `thornyui-widgets` crate builds interfaces as a retained tree of widgets.
An application builds `Element`s from its state, and a `Ui` keeps their
identity across rebuilds, lays them out, paints them into a `Scene` and routes
input to them. A `Ui` has no window of its own. Its host passes it the
window's size, scale, state and input, renders what it paints, and carries out
the messages, window requests and clipboard requests the widgets produce.
`thornyui-app` is that host on Wayland, and the crate's own tests drive a `Ui`
directly.

```toml
[dependencies]
thornyui-widgets = { path = "../thornyui/crates/thornyui-widgets" }
```

The widgets are single- and multi-line text labels (selection off by default,
opt-in via `.selectable(true)`, `.muted()` for hints) and `heading`s at three
levels, buttons with a label, an icon or both (`icon_button`), in the neutral,
primary or destructive tone or `.plain()` with no fill at rest (buttons and
sliders also come in a smaller `.compact()` size), single-line `text_input` boxes, which
`.password()` turns into password fields that hide their text behind dots with
an eye button to show it, multi-line `text_area` boxes, `scroll_view`, `list_view`, `virtual_list` (which
builds only the rows in view), `carousel`, `container` (padding, size limits,
alignment and a background), horizontal and vertical stacks with spacers, and
`layers` for in-window dialogs, dropdowns, tooltips and toasts (a `container`
draws itself as a `.card()` that groups controls or a `.dialog()`), `checkbox`, `radio`, `switch`, `disclosure` (a label with a chevron
that shows or hides a section), `slider` (a thick fill on a thinner track with a handle to take
hold of, `.step()`s, a mark at the `.previous()` value and a grey `.muted()`
look), `progress_bar`, `spinner`, `grid`, `zstack`,
`icon` (bundled glyphs or the application's own SVG icons), `image` and
`canvas` for custom drawing. Stacks shrink
text that does not fit, so wrapping text grows taller instead of overflowing,
and mirror in right-to-left themes. Tab and Shift+Tab move keyboard
focus, Enter and Space press the focused button, and a click only counts when
the button is released over the button it started on. Text fields support
selection, clipboard copy/cut/paste, undo/redo, editing by grapheme or
(with Control) by word, and input method text. A window's view fills
it by default; `Overflow::Auto` instead scrolls the whole view once it
overflows. `list_view`, `virtual_list` and `carousel` enable smooth kinetic
scrolling and trackpad / touch / stylus overscroll bounce by default.

### Animation

`motion` wraps any element and animates it:

- Layout changes: when a rebuild or a resize puts the element somewhere else
  or gives it another size, it moves and resizes there on a spring or curve,
  laying out its content at every step, so text rewraps instead of stretching.
  Scrolling and animated ancestors do not count as moving. Give elements a key
  where siblings come and go, and lists reorder, grow and shrink smoothly.
- Poses on top of layout: an entrance, an exit that can collapse the element's
  space, keyframes that play when a trigger changes, and scroll-driven
  effects that follow the element's place in the viewport, like CSS
  `animation-timeline: view()`.
- Dragging: the element follows a mouse, finger or stylus exactly, even while
  its layout animates, and when let go it springs back to its place with the
  speed it was thrown at.

A moving element's offset snaps to whole physical pixels, so every frame draws
the same pixels as at rest, shifted. Fading goes through opacity groups.

Any widget can animate what it paints or lays out with `PaintCx::animate` and
`LayoutCx::animate`, CSS `transition` for a single value. The built-in
controls use it throughout:

The controls move on an exponential ease-out, which covers most of the way at
once and settles in a short tail:

- Buttons, marks and sliders fade a highlight in under the pointer and
  keyboard focus, and all but sliders dim while pressed. Window buttons light
  up at once under the pointer, the close button in red, and have no pressed
  look.
- A checkbox fills with the accent and draws its tick in stroke first; a radio
  grows its dot into place; a switch slides its knob across, stretching it
  toward the other end while held. A switch's knob also follows a drag, and
  slides to the nearer end when let go.
- A focused text field fades its edge to the focus color. A password field's
  eye cross-fades between open and shut.
- A slider's handle glides to a value picked by a click or a key, follows a
  pointer that holds it, or stops at each step when those are far apart, and
  grows taller and slimmer on a spring while held. Progress bars glide to each
  new value on a spring, and an indeterminate bar eases through each sweep,
  redrawn at the display's frame rate like a spinner.
- A disclosure's chevron slides and cross-fades into its new direction.

`Ui::scroll_to` and
`Ui::scroll_into_view` scroll a container with any transition, carrying the
momentum of a fling in progress; input from the user takes over at any moment.
A `Ui` set to reduce motion settles every animation at once. Windows draw
frames only while something moves.

### Pointing devices

A `Ui` keeps a mouse or trackpad, a touchscreen and a stylus apart, and widgets
learn which one an event came from with `EventCx::pointer_kind`:

- A mouse hovers, clicks, selects text and drags scrollbar thumbs. Dragging
  over scrollable content does not scroll it; the wheel and trackpad do.
- A finger taps like a click. Once it moves 8 logical pixels, the innermost
  scroll container that can scroll that way takes the drag, cancels the press
  and moves its content with the finger, and a quick lift lets it coast.
- A stylus on a graphics tablet or pen display hovers like a mouse, with its
  own cursor, and its tip taps and drags content like a finger, starting the drag after 6 pixels. Pressed on
  a scrollbar, the tip drags the thumb instead. The first barrel button presses
  the secondary button and the second the middle one. `EventCx::stylus` gives
  the tool (pen, eraser and so on), pressure and tilt. While a stylus is in
  range of a window, touches on it are ignored, so the hand holding the pen can
  rest on the screen.

A press belongs to the device that made it: only that device's release or lift
ends it. A widget that wants a finger or stylus drag for itself, such as a
slider, calls `EventCx::capture_drag` when pressed and then receives the drag
as pointer movement.

## Applications

The `thornyui-app` crate builds windowed Wayland applications on top of
`thornyui-widgets`, and re-exports its widgets. An application implements `App`:
its state, the messages that change it, and a `view` that builds each window's
widgets from the state. `thornyui_app::run` connects to the compositor, opens
the first window, routes pointer and keyboard input to the widgets, passes their
messages to `App::update`, and redraws with `Renderer` when something changes.
`run_with` takes `RunOptions`; `RunOptions::hermetic()` uses only the bundled
font, reads no desktop settings and draws with the CPU, so a recovery tool
needs nothing beyond its binary and the compositor connection. Such an
application never starts wgpu or loads a graphics driver. With the default
fonts, the system's fonts are scanned only once text needs a character the
bundled font lacks.

`AppContext` also runs timers (`after`, `every`), background tasks (`spawn`),
scrolls with `scroll_to` and `scroll_into_view`, and hands out a `Proxy` that
other threads use to send messages. The
application and its windows live in an `AppHost`, which knows nothing about
Wayland: `run` is its Wayland platform, and other platforms, such as a
compositor showing ThornyUI windows in its own process, can drive an `AppHost`
themselves.

```toml
[dependencies]
thornyui-app = { path = "../thornyui/crates/thornyui-app" }
```

The runtime handles every seat the compositor announces, reads styluses
through `zwp_tablet_v2` and sets their cursors through `wp_cursor_shape_v1`.
Clipboard and primary selection transfers never block: they are read and
written a little at a time on the event loop, with a size cap and a timeout.
Files and text dropped on a window arrive as `AppEvent::Dropped`, monitors
come and go through `App::output_event`, and windows draw with the CPU into
shared memory when the graphics device is missing or lost, redrawing only
what changed since the frame each buffer holds.

`cargo run --example gallery` shows every built-in control in each of its
states, grouped on cards: text and password fields, text areas, buttons with
labels and icons, headings, checkboxes, radios, switches, progress bars, a
spinner, sliders, a light and dark scheme, and a permission dialog with a
section that folds away. `cargo run --example counter` opens a small example
window,
`cargo run --example text_and_scroll` showcases multi-line labels, input
boxes, physics scrolling, overscroll bounce, scrollbars, and surface overflow
behavior, and `cargo run --example animations` tours easing curves and
springs, a card to drag while it resizes and floats on its own, a list that
animates insertions, removals and reordering, scroll-driven effects with
animated scrolling, and the controls' transitions.

### Windows

An application can open any number of windows. Each has a `WindowId`; the
first is `WindowId::MAIN`, and `AppContext::open` opens more from `App::start`
or `App::update`. It takes one of:

- `ToplevelSettings`: an ordinary window with a size, size limits, an app ID,
  whether it can be resized, and optionally a parent, which makes it a
  dialog. A window that cannot be resized asks the compositor to keep its
  size by giving it equal minimum and maximum sizes.
- `PopupSettings`: a menu or tooltip next to an area of another window.
  `AppContext::bounds` finds where a named widget sits, and
  `PopupPlacement::below` and `above` place the popup next to it. The placement
  also sets the anchor, gravity, offset and how the compositor may slide, flip
  or resize a popup that does not fit. Grabbing popups close on Escape and on
  clicks outside them, and a popup can open popups of its own.
- `LayerSettings`: a surface on the wlr layer shell, such as a panel, dock,
  overlay or wallpaper. It sets the layer, the anchored edges, the size, the
  exclusive zone that other windows keep clear of, margins, keyboard
  interactivity, the namespace and the output. `LayerSettings::bar` makes a
  panel along one edge. A transparent layer surface can ask the compositor
  to blur what is behind it, and limit the parts that take input.
- `LockSettings`: a lock screen on one output through `ext-session-lock-v1`.
  The first one locks the session and closing the last one unlocks it.

`App::view`, `App::title`, `App::icon`, `App::theme` and `App::decorations`
take the window's id, so each window has its own widgets, title, icon and
colors while all of them share the application's state. `App::icon` returns
an `Icon`: a theme icon name, images, or both, which the runtime sends through
`xdg-toplevel-icon` whenever it changes. `App::event` reports each window's
size, popup position, scale, focus, state and closing, and
`App::close_requested` can keep a window open.

`AppContext::window_action` changes a window: it maximizes, minimizes or
fullscreens a toplevel, changes its size limits or whether it can be resized,
moves or resizes a popup,
moves a layer surface to another layer or edge or changes its size,
exclusive zone, margins or keyboard interactivity, sets input regions and
blur, and asks the compositor to raise a window through `xdg-activation`. `AppContext::close` closes
a window and its popups, and `run` returns when the last window closes or the
application calls `AppContext::exit`.

`cargo run --example windows` opens documents with their own
titles, icons and accents, a popup menu, an about dialog and a panel.

### Title bars

Each window draws its own title bar unless the application says otherwise.
`App::decorations` receives the window's state (title, focus, maximized,
fullscreen) and returns one of:

- `Decorations::client(bar)`: the application draws `bar` above the view and
  keeps a thin resize border inside the window's edges.
- `Decorations::frameless()`: no title bar; the view fills the window.
- `Decorations::compositor()`: the compositor draws the decorations.

A floating window that draws its own frame has a hairline outline and corners
rounded to 10 logical pixels (`Decorations::corner_radius` changes that); the
title bar and view sit inside the outline and are clipped to the rounding, and
the surface stays transparent outside it. Maximized, fullscreen and tiled
windows have square corners and no outline.

The default, `Decorations::adaptive(window, title_bar())`, draws the built-in
title bar, hides it in fullscreen, and gives way to the compositor's decorations
on compositors that insist on drawing them.

The built-in `title_bar()` is a faint band over the window background with a
hairline along its bottom, showing the window title in semibold with thin
minimize, maximize and close buttons. Each button is a box from the top of the
bar down to the hairline that lights up whole under the pointer, the close
button in red; the outermost one reaches the window's edge, so the corner of a
maximized window still presses it. Its builder sets the height, the title
text and alignment, items before and after the title, a widget in place of the
title (such as a search field), which window buttons appear and on which side,
and the background.
Dragging the bar moves the window, a double click maximizes or restores it, and
a right click opens the compositor's window menu. Pressing the bar keeps
keyboard focus where it was.

A title bar can also be any element. Build one from `drag_area` (moves the
window), `window_button` (minimize, maximize or close) and any other widget.
Widgets send window requests with `EventCx::window_request`, and `App::update`
sends window actions with `AppContext::window_action`.

`cargo run --example title_bar` switches between title bar
styles.

## Testing

Run `cargo test --workspace --locked` to test all crates, and
`cargo doc --locked --no-deps --open` to browse the API. The rendering tests
need a graphics adapter. Mesa's lavapipe is enough on machines without a GPU:
run the tests with `WGPU_ADAPTER_NAME=llvmpipe` to select it.

`thornyui-app`'s `cage` test starts the cage compositor on wlroots' headless
backend and runs an app inside it. A second Wayland client then plays the
user. It moves and clicks a virtual pointer, types on a virtual keyboard,
changes the output's scale and mode, and reads and closes windows through the
foreign toplevel protocol. The test checks the app's reports at each step, and
checks pixels in screenshots when `grim` is installed. It runs seven sessions:

- Compositor-drawn decorations: widgets, keyboard focus, text editing, scale 2
  and a new output mode.
- Client-drawn decorations: hovering and pressing the title bar's buttons,
  dragging, double and right clicks, a custom bar with its own button,
  frameless and fullscreen windows, title changes, and scale 2.
- Several windows: a menu below its button, a submenu, Escape and clicks
  outside closing menus, a menu that moves, a second window with its own
  title, theme and widgets, a dialog that cannot be resized and whose title
  bar leaves out the maximize button, and the app outliving its main window.
- Layer surfaces and icons: a panel that reserves space, moves to the other
  edge and grows, a menu that opens from the panel, a transparent overlay
  that takes the keyboard, and window icons that change.
- Text and physics scrolling: non-selectable vs selectable multi-line labels,
  Wayland clipboard copy/paste, `TextInput` and `TextArea` editing and
  undo/redo, mouse wheel line scrolling, trackpad smooth pixel scrolling,
  kinetic coasting and overscroll bounce, overlay scrollbar rendering and thumb
  dragging, virtual `wl_touch` tap/drag/fling/overscroll, `Carousel`, and
  surface overflow-only scrolling.
- Interactive resizing: dragging a window's corner on a 144 Hz output. The test
  prints how many sizes the window committed per second and how long each took,
  and fails when the window falls behind the refresh rate.
- Stylus input on a virtual pen: hover cursors, taps on a button and a text
  field, dragging a list with coasting while a mouse drag over the same list
  leaves it in place, dragging a scrollbar thumb, touches ignored while the pen
  is in range, the barrel button opening the window menu, and moving the window
  by its title bar.

Stock cage has no layer shell, window icons, tablets, cursor shapes, virtual
touch or pen, or interactive resizing, so the last four sessions need the
patched cage that `crates/thornyui-app/tests/cage/build.sh` builds into
`target/thornyui-cage/cage`. The script downloads cage 0.3.1 and applies
[`thornyui-cage.patch`](crates/thornyui-app/tests/cage/thornyui-cage.patch),
which adds those protocols and a virtual touchscreen and pen that read events
from sockets, sends title changes to other clients, resizes windows that have a
parent from their right and bottom edges, and reports layer geometry, focus,
icons, toplevel size limits, each resize commit and the stylus cursor on stderr
for the test. It needs meson, ninja, a C compiler, the wayland-protocols
development files and the wlroots 0.20 development files, which it downloads
on Fedora if they are missing. The test uses that cage when it exists, then
`cage` on `PATH`, and skips the last four sessions on any other cage.

- `THORNYUI_CAGE=<path>` picks the cage binary.
- `THORNYUI_CAGE_RENDERER=gles2` runs cage on the GPU instead of `pixman`.
- `THORNYUI_CAGE_SHOTS=<dir>` keeps the screenshots.
- `THORNYUI_SKIP_CAGE=1` skips the test.
- `cargo test -p thornyui-app --test cage -- windows` runs only the sessions
  whose names contain `windows`.

The library is MIT-licensed. Instrument Sans is distributed under the
[SIL Open Font License](crates/thornyui/assets/fonts/OFL.txt).

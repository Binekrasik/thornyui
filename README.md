# ThornyUI

ThornyUI is a Rust library for drawing shell interfaces with wgpu. It provides
controls, panel materials, typography, glyphs, icon decoding, and drop shadows.

Controls paint into a `Scene`, a display list of rounded boxes, images, and
text. `Renderer` draws a scene into any wgpu texture, such as a window
surface's current frame. `Headless` owns its own device and returns frames as
images, so it works with no window or display.

```toml
[dependencies]
thornyui = { path = "../thornyui" }
```

ThornyUI re-exports `wgpu` and `cosmic_text`. Use these re-exports so that the
application and the library share one version of each.

Each frame, an application:

1. Keeps one `TextSystem`, `Glyphs` cache, and `Renderer` (or `Headless`).
2. Builds a `Theme` from `ThemeOptions`.
3. Lays out `Rect`s and paints controls into a `Scene` at the window's scale,
   passing each control's hover, selection, and focus as a `ControlState`.
4. Renders the scene with `Renderer::render` or `Headless::render`.

The application owns its windows, layout, and input. It hit tests pointer
events with `Rect::contains`.

`cargo run --example headless -- out.png` renders a sample Start panel
offscreen and writes the result to `out.png`.

## Applications

The `thornyui-app` crate in [`app/`](app) builds windowed Wayland applications
on top of this library. An application implements `App`: its state, the
messages that change it, and a `view` that builds widgets from the state.
`thornyui_app::run` opens the window with winit, routes pointer and keyboard
input to the widgets, passes their messages to `App::update`, and redraws with
`Renderer` when something changes.

```toml
[dependencies]
thornyui-app = { path = "../thornyui/app" }
```

The widgets are text, buttons, single-line text fields, and horizontal and
vertical stacks with spacers. Tab and Shift+Tab move keyboard focus, Enter and
Space press the focused button, and a click only counts when the button is
released over the button it started on. Text fields edit by grapheme or, with
Control, by word, and accept input method text.

`cargo run -p thornyui-app --example counter` opens a small example window.

### Title bars

Each window draws its own title bar unless the application says otherwise.
`App::decorations` receives the window's state (title, focus, maximized,
fullscreen) and returns one of:

- `Decorations::client(bar)`: the application draws `bar` above the view and
  keeps a thin resize border inside the window's edges.
- `Decorations::frameless()`: no title bar; the view fills the window.
- `Decorations::compositor()`: the compositor draws the decorations.

The default, `Decorations::adaptive(window, title_bar())`, draws the built-in
title bar, hides it in fullscreen, and gives way to the compositor's decorations
on compositors that insist on drawing them.

The built-in `title_bar()` shows the window title with minimize, maximize and
close buttons. Its builder sets the height, the title text and alignment, items
before and after the title, a widget in place of the title (such as a search
field), which window buttons appear and on which side, and the background.
Dragging the bar moves the window, a double click maximizes or restores it, and
a right click opens the compositor's window menu. Pressing the bar keeps
keyboard focus where it was.

A title bar can also be any element. Build one from `drag_area` (moves the
window), `window_button` (minimize, maximize or close) and any other widget.
Widgets send window requests with `EventCx::window_action`, and `App::update`
sends them with `AppContext::window_action`.

`cargo run -p thornyui-app --example title_bar` switches between title bar
styles.

## Testing

Run `cargo test --workspace --locked` to test both crates, and
`cargo doc --locked --no-deps --open` to browse the API. The rendering tests
need a graphics adapter. Mesa's lavapipe is enough on machines without a GPU:
run the tests with `WGPU_ADAPTER_NAME=llvmpipe` to select it.

When `cage` is installed, `thornyui-app`'s `cage` test starts it on wlroots'
headless backend and runs a window inside it. A second Wayland client then
plays the user. It moves and clicks a virtual pointer, types on a virtual
keyboard, changes the output's scale and mode, and closes the window through
the foreign toplevel protocol. The test checks the app's reports at each step,
and checks pixels in screenshots when `grim` is installed. It runs once with
compositor-drawn decorations and once with client-drawn ones. The second run
exercises the title bar: hovering and pressing its buttons, dragging, double
and right clicks, a custom bar with its own button, frameless and fullscreen
windows, title changes, and scale 2.

- `THORNYUI_CAGE_RENDERER=gles2` runs cage on the GPU instead of `pixman`.
- `THORNYUI_CAGE_SHOTS=<dir>` keeps the screenshots.
- `THORNYUI_SKIP_CAGE=1` skips the test.

The library is MIT-licensed. Instrument Sans is distributed under the
[SIL Open Font License](assets/fonts/OFL.txt).

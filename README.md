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

Run `cargo test --locked` to test the library, and
`cargo doc --locked --no-deps --open` to browse the API. The rendering tests
need a graphics adapter. Mesa's lavapipe is enough on machines without a GPU:
run the tests with `WGPU_ADAPTER_NAME=llvmpipe` to select it.

The library is MIT-licensed. Instrument Sans is distributed under the
[SIL Open Font License](assets/fonts/OFL.txt).

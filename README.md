# ThornyUI

ThornyUI is a Rust library for GPUI applications. It provides controls, panel
materials, typography, glyphs, icon decoding, and drop shadows.

Add the library to a GPUI application's dependencies and use the same GPUI
package and version in the application:

```toml
[dependencies]
thornyui = { path = "../thornyui" }
gpui = { package = "gpui-ce", version = "=0.3.0", default-features = false, features = ["wayland"] }
```

Register the bundled font with `thornyui::fonts::register` during app startup.
Use `thornyui::Theme::new` with `thornyui::ThemeOptions` to set the appearance
when composing controls. The application supplies the GPUI platform and owns
its windows and input handlers.

Run `cargo test --locked` to test the library and
`cargo doc --locked --no-deps --open` to browse the API.

The library is MIT-licensed. Instrument Sans is distributed under the
[SIL Open Font License](assets/fonts/OFL.txt).

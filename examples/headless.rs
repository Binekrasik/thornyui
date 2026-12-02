//! A headless app: lays out a small Start panel, renders it offscreen with wgpu and
//! writes the frame to a PNG file.
//!
//! ```sh
//! cargo run --example headless -- /tmp/thornyui.png
//! ```
use std::{error::Error, path::PathBuf};
use thornyui::{
    Bounds, Glyph, Glyphs, Headless, Rect, Scene, TextSystem, Theme, ThemeOptions,
    controls::{self, ControlState},
    images::fallback_icon,
    rgba,
    shadow::Shadows,
    theme::{PADDING, PANEL_RADIUS, TEXT_CONTROL, TEXT_GROUP},
};

const WIDTH: u32 = 480;
const HEIGHT: u32 = 360;
const SCALE: f32 = 1.5;
const SHADOW_BLUR: u16 = 24;

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args_os().nth(1).map_or_else(
        || std::env::temp_dir().join("thornyui-headless.png"),
        PathBuf::from,
    );

    let mut headless = Headless::new()?;
    let info = headless.adapter();
    println!("adapter: {} ({:?})", info.name, info.backend);

    let theme = Theme::new(ThemeOptions::default());
    let mut text = TextSystem::new();
    let mut glyphs = Glyphs::new();
    let mut shadows = Shadows::new();
    let scene = start_panel(&theme, &mut text, &mut glyphs, &mut shadows);

    let (width, height) = (physical(WIDTH), physical(HEIGHT));
    let frame = headless.render(&scene, width, height, rgba(0x3a6e_a5ff))?;
    std::fs::write(&path, frame.encode_png()?)?;
    println!(
        "{} primitives, {width} × {height} px, written to {}",
        scene.len(),
        path.display()
    );
    Ok(())
}

/// The kind of frame a shell draws: a shadowed panel with a search field, rows and a tooltip.
fn start_panel(
    theme: &Theme,
    text: &mut TextSystem,
    glyphs: &mut Glyphs,
    shadows: &mut Shadows,
) -> Scene {
    let mut scene = Scene::new(SCALE);
    let panel = Rect::new(40, 30, 320, 290);
    let shadow = shadows.get(panel.width, panel.height, SHADOW_BLUR, 10);
    controls::drop_shadow(&mut scene, panel, &shadow, SHADOW_BLUR);
    controls::panel_surface(&mut scene, panel, theme, theme.panel_fill, PANEL_RADIUS);

    let inner = panel.x + PADDING;
    let width = panel.width - 2 * PADDING;
    let mut y = panel.y + PADDING;
    let heading = Rect::new(inner, y, width, theme.heading_height());
    controls::heading(&mut scene, text, theme, heading, "Start", TEXT_GROUP);
    y += heading.height + 4;

    let search = Rect::new(inner, y, width, theme.search_height());
    controls::search_field(
        &mut scene,
        text,
        theme,
        search,
        "",
        "Search apps and settings",
        true,
    );
    y += search.height + 8;

    let icon = fallback_icon();
    let rows = [
        ("Files", ControlState::default()),
        (
            "Terminal with a name far too long for its row",
            ControlState {
                hovered: true,
                ..ControlState::default()
            },
        ),
        (
            "Settings",
            ControlState {
                selected: true,
                ..ControlState::default()
            },
        ),
    ];
    let row_height = theme.app_row_height();
    for (name, state) in rows {
        let row = Rect::new(inner, y, width, row_height);
        controls::flat_control(&mut scene, row, theme, state);
        let icon_box = Rect::new(row.x + 8, row.y, 26, row.height);
        controls::app_icon(&mut scene, &icon, icon_box, 26);
        let label_box = Rect::new(row.x + 44, row.y, row.width - 44 - 40, row.height);
        controls::label(
            &mut scene,
            text,
            theme,
            label_box,
            name,
            TEXT_CONTROL,
            theme.text_primary,
        );
        let pin = Rect::new(row.right() - 36, row.y + (row.height - 32) / 2, 32, 32);
        controls::glyph(
            &mut scene,
            glyphs,
            Glyph::Pin,
            pin,
            16,
            theme.text_secondary,
        );
        y += row_height;
    }

    let close = Rect::new(panel.right() - 40, panel.y + PADDING, 32, 32);
    controls::destructive_control(
        &mut scene,
        close,
        theme,
        ControlState {
            hovered: true,
            ..ControlState::default()
        },
    );
    controls::glyph(
        &mut scene,
        glyphs,
        Glyph::Close,
        close,
        16,
        theme.text_primary,
    );
    controls::tooltip(
        &mut scene,
        text,
        theme,
        close,
        "Close",
        Bounds::new(
            0.0,
            0.0,
            f32::from(u16::try_from(WIDTH).unwrap_or(u16::MAX)),
            f32::from(u16::try_from(HEIGHT).unwrap_or(u16::MAX)),
        ),
    );
    scene
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the example's sizes are small and positive"
)]
fn physical(logical: u32) -> u32 {
    (f64::from(logical) * f64::from(SCALE)).round() as u32
}

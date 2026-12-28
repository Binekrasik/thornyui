//! Renders scenes offscreen with wgpu and checks the pixels.
//!
//! Needs a graphics adapter; Mesa's lavapipe or llvmpipe is enough on machines without a GPU.
use std::sync::Arc;
use thornyui::{
    Bounds, Glyph, Glyphs, Headless, Image, Quad, Rect, Rgba, Scene, TextSystem, Theme,
    ThemeOptions,
    controls::{self, ControlState},
    rgba,
    theme::TEXT_CONTROL,
};

const BACKGROUND: Rgba = rgba(0x0000_00ff);

fn headless() -> Headless {
    Headless::new().expect("a graphics adapter for headless rendering")
}

fn assert_near(actual: [u8; 4], expected: [u8; 4], tolerance: u8, what: &str) {
    let close = actual
        .iter()
        .zip(expected)
        .all(|(a, e)| a.abs_diff(e) <= tolerance);
    assert!(
        close,
        "{what}: got {actual:?}, expected {expected:?} ± {tolerance}"
    );
}

fn pixel(image: &Image, x: u32, y: u32) -> [u8; 4] {
    image.pixel(x, y).expect("pixel inside the frame")
}

#[test]
fn boxes_fill_outline_round_and_blend() {
    let mut headless = headless();
    let mut scene = Scene::new(1.0);
    scene.fill(Rect::new(0, 0, 20, 20), rgba(0xff00_00ff));
    scene.fill(Rect::new(10, 0, 10, 20), rgba(0x0000_ff80));
    scene.quad(
        Quad::filled(Rect::new(30, 0, 20, 20), rgba(0x00ff_00ff)).border(4.0, rgba(0xffff_ffff)),
    );
    scene.quad(Quad::filled(Rect::new(60, 0, 20, 20), rgba(0xffff_00ff)).rounded(10.0));
    let frame = headless
        .render(&scene, 80, 20, BACKGROUND)
        .expect("rendered frame");

    assert_near(pixel(&frame, 5, 10), [255, 0, 0, 255], 1, "opaque fill");
    assert_near(
        pixel(&frame, 15, 10),
        [127, 0, 128, 255],
        2,
        "half blue over red",
    );
    assert_near(pixel(&frame, 31, 10), [255, 255, 255, 255], 1, "border");
    assert_near(
        pixel(&frame, 40, 10),
        [0, 255, 0, 255],
        1,
        "interior inside the border",
    );
    assert_near(
        pixel(&frame, 70, 10),
        [255, 255, 0, 255],
        1,
        "circle center",
    );
    assert_near(
        pixel(&frame, 60, 0),
        [0, 0, 0, 255],
        1,
        "rounded-off corner",
    );
    assert_near(
        pixel(&frame, 25, 10),
        [0, 0, 0, 255],
        0,
        "background between boxes",
    );
}

#[test]
fn clips_cut_primitives_and_scale_maps_to_physical_pixels() {
    let mut headless = headless();
    let mut scene = Scene::new(2.0);
    scene.push_clip(Bounds::new(0.0, 0.0, 5.0, 10.0));
    scene.fill(Rect::new(0, 0, 10, 10), rgba(0xffff_ffff));
    scene.pop_clip();
    let frame = headless
        .render(&scene, 40, 20, BACKGROUND)
        .expect("rendered frame");
    assert_near(
        pixel(&frame, 9, 19),
        [255, 255, 255, 255],
        0,
        "inside the scaled clip",
    );
    assert_near(pixel(&frame, 10, 5), [0, 0, 0, 255], 0, "past the clip");
    assert_near(pixel(&frame, 30, 5), [0, 0, 0, 255], 0, "past the box");
}

#[test]
fn images_and_masks_sample_the_atlas() {
    let mut headless = headless();
    let image = Arc::new(
        Image::from_rgba(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 128]).expect("2 × 1 image"),
    );
    let mut glyphs = Glyphs::new();
    let mask = glyphs.get(Glyph::Plus, 32);
    let mut scene = Scene::new(1.0);
    scene.image(Rect::new(0, 0, 2, 1), &image, 1.0);
    scene.mask(Rect::new(10, 0, 32, 32), &mask, rgba(0x00c0_ffff));
    let frame = headless
        .render(&scene, 48, 32, BACKGROUND)
        .expect("rendered frame");
    assert_near(
        pixel(&frame, 0, 0),
        [255, 0, 0, 255],
        1,
        "opaque image pixel",
    );
    assert_near(
        pixel(&frame, 1, 0),
        [0, 128, 0, 255],
        2,
        "translucent image pixel",
    );
    let tinted = (10..42)
        .flat_map(|x| (0..32).map(move |y| (x, y)))
        .map(|(x, y)| pixel(&frame, x, y))
        .filter(|p| p[0] == 0 && p[1] > 150 && p[2] > 200)
        .count();
    assert!(
        tinted > 20,
        "the plus glyph draws in the tint, {tinted} pixels"
    );
    assert_eq!(headless.renderer().cached_images(), 2);

    drop(scene);
    drop(image);
    headless
        .render(&Scene::new(1.0), 4, 4, BACKGROUND)
        .expect("empty frame");
    assert_eq!(
        headless.renderer().cached_images(),
        1,
        "the dropped image's texture is freed, the cached glyph's is kept"
    );
}

#[test]
fn a_shell_panel_draws_its_controls() {
    let mut headless = headless();
    let theme = Theme::new(ThemeOptions::default());
    let mut text = TextSystem::bundled_only();
    let mut glyphs = Glyphs::new();
    let mut scene = Scene::new(1.0);
    let panel = Rect::new(0, 0, 200, 100);
    controls::panel_surface(&mut scene, panel, &theme, theme.panel_fill, 0);
    let row = Rect::new(8, 8, 184, 40);
    controls::flat_control(
        &mut scene,
        row,
        &theme,
        ControlState {
            hovered: true,
            focused: true,
            ..ControlState::default()
        },
    );
    controls::label(
        &mut scene,
        &mut text,
        &theme,
        Rect::new(16, 8, 140, 40),
        "Files",
        TEXT_CONTROL,
        theme.text_primary,
    );
    controls::glyph(
        &mut scene,
        &mut glyphs,
        Glyph::Close,
        Rect::new(160, 8, 32, 40),
        16,
        theme.text_primary,
    );
    let frame = headless
        .render(&scene, 200, 100, rgba(0xffff_ffff))
        .expect("rendered frame");

    // The translucent panel tint over a white backdrop, as the theme's contrast test computes it.
    let tint = theme.panel_fill;
    let over_white = |c: f32| c * tint.alpha + (1.0 - tint.alpha);
    let expected = Rgba {
        red: over_white(tint.red),
        green: over_white(tint.green),
        blue: over_white(tint.blue),
        alpha: 1.0,
    };
    assert_near(
        pixel(&frame, 100, 80),
        expected.to_bytes(),
        2,
        "panel material",
    );
    let hover = pixel(&frame, 150, 40);
    assert!(
        hover[0] > pixel(&frame, 100, 80)[0],
        "hover lightens the row: {hover:?}"
    );

    let bright = |x0: u32, x1: u32| {
        (x0..x1)
            .flat_map(|x| (12..44).map(move |y| (x, y)))
            .filter(|&(x, y)| pixel(&frame, x, y)[0] > 200)
            .count()
    };
    assert!(bright(16, 60) > 30, "the label's glyphs are drawn");
    assert!(bright(168, 184) > 10, "the close glyph is drawn");
    assert_eq!(bright(60, 150), 0, "nothing draws past the short label");
}

#[test]
fn invalid_frame_sizes_are_errors() {
    let mut headless = headless();
    assert!(
        headless
            .render(&Scene::new(1.0), 0, 10, BACKGROUND)
            .is_err()
    );
    assert!(
        headless
            .render(&Scene::new(1.0), u32::MAX, 10, BACKGROUND)
            .is_err()
    );
}

#[test]
fn the_cpu_draws_what_the_gpu_draws() {
    use thornyui::software;
    let glyph = Arc::new(
        Image::from_rgba(
            4,
            4,
            (0..16).flat_map(|i| [255, 255, 255, i * 16]).collect(),
        )
        .expect("a valid mask"),
    );
    for (scale, gliding) in [(1.0, false), (1.2, false), (1.5, false), (1.2, true)] {
        let mut scene = Scene::new(scale);
        scene.gliding(gliding, |scene| paint(scene, &glyph));
        let background = rgba(0x1020_30ff);
        let gpu = headless()
            .render(&scene, 120, 64, background)
            .expect("a frame");
        let cpu = software::render(&scene, 120, 64, background).expect("a frame");
        let mut worst = (0, 0, 0, [0; 4], [0; 4]);
        for y in 0..64 {
            for x in 0..120 {
                let (a, b) = (pixel(&gpu, x, y), pixel(&cpu, x, y));
                for channel in 0..4 {
                    let difference = a[channel].abs_diff(b[channel]);
                    if difference > worst.0 {
                        worst = (difference, x, y, a, b);
                    }
                }
            }
        }
        let (difference, x, y, a, b) = worst;
        assert!(
            difference <= 6,
            "the renderers differ by {difference} levels at {x},{y}, {scale}x, gliding: \
             {gliding}: gpu {a:?}, cpu {b:?}"
        );
    }
}

/// A shadow, bordered and clipped boxes and glows, for both renderers to draw.
fn paint(scene: &mut Scene, glyph: &Arc<Image>) {
    use thornyui::{
        Quad,
        scene::{Corners, Glow, Shadow},
    };
    scene.shadow(Shadow {
        bounds: Bounds::new(8.0, 8.0, 40.0, 24.0),
        corner_radius: 6.0,
        blur: 8.0,
        color: rgba(0x0000_0080),
        hollow: true,
    });
    scene.quad(
        Quad::filled(Bounds::new(8.0, 8.0, 40.0, 24.0), rgba(0x3366_ccff))
            .corners(Corners {
                top_left: 10.0,
                bottom_right: 4.0,
                ..Corners::default()
            })
            .gradient(rgba(0xcc66_33c0), 30.0)
            .border(1.5, rgba(0xffff_ffa0)),
    );
    scene.push_rounded_clip(Bounds::new(50.0, 4.0, 20.0, 30.0), 8.0);
    scene.fill(Bounds::new(40.0, 0.0, 40.0, 40.0), rgba(0x22aa_44ff));
    scene.mask(Bounds::new(55.0, 10.0, 8.0, 8.0), glyph, rgba(0xffff_ffff));
    let glow = Glow {
        bounds: Bounds::new(50.0, 14.0, 24.0, 24.0),
        corner_radii: Corners {
            top_right: 7.0,
            bottom_right: 3.0,
            ..Corners::default()
        },
        edge: 0.0,
        x: 62.0,
        y: 18.0,
        radius: 14.0,
        color: rgba(0xffcc_88c0),
    };
    scene.glow(glow);
    scene.pop_clip();
    scene.glow(Glow { edge: 1.5, ..glow });
}

#[test]
fn opacity_groups_fade_as_one_picture_on_both_renderers() {
    use thornyui::software;
    // Plain boxes sit on whole pixels at 1.25x: the renderers anti-alias the corners of plain
    // boxes between pixels differently, which is not what this test is about.
    let mut scene = Scene::new(1.25);
    scene.fill(Bounds::new(0.0, 0.0, 80.0, 40.0), rgba(0x2040_60ff));
    scene.push_opacity(0.5);
    scene.fill(Bounds::new(4.0, 4.0, 40.0, 24.0), rgba(0xff00_00ff));
    // Overlaps the red box: inside a group it covers the red instead of letting it through.
    scene.fill(Bounds::new(20.0, 8.0, 40.0, 24.0), rgba(0x00ff_00ff));
    scene.push_opacity(0.5);
    scene.quad(Quad::filled(Bounds::new(30.0, 12.0, 30.3, 20.0), rgba(0x0000_ffff)).rounded(5.0));
    scene.pop_opacity();
    scene.pop_opacity();
    // An opaque group and an invisible one draw as if there were no group and nothing.
    scene.push_opacity(1.0);
    scene.fill(Bounds::new(64.0, 4.0, 8.0, 4.0), rgba(0xffff_ffff));
    scene.pop_opacity();
    scene.push_opacity(0.0);
    scene.fill(Bounds::new(64.0, 20.0, 8.0, 8.0), rgba(0xffff_ffff));
    scene.pop_opacity();
    let background = rgba(0x0000_00ff);
    let (width, height) = (100, 50);
    let gpu = headless()
        .render(&scene, width, height, background)
        .expect("a frame");
    let cpu = software::render(&scene, width, height, background).expect("a frame");
    for y in 0..height {
        for x in 0..width {
            assert_near(
                pixel(&gpu, x, y),
                pixel(&cpu, x, y),
                2,
                &format!("pixel {x},{y}"),
            );
        }
    }
    // Where green covers red, the group shows half green over the backdrop and no red.
    let overlap = pixel(&cpu, 35, 15);
    assert_near(
        overlap,
        [0x10, 0xa0, 0x30, 0xff],
        2,
        "green over red, half faded",
    );
    assert_near(
        pixel(&cpu, 86, 7),
        [0xff, 0xff, 0xff, 0xff],
        0,
        "opaque group",
    );
    assert_near(
        pixel(&cpu, 86, 28),
        [0x20, 0x40, 0x60, 0xff],
        0,
        "invisible group",
    );
}

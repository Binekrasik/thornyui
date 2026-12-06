//! Widgets that show pictures: [`IconView`] for monochrome icons, [`ImageView`] for images in
//! their own colors, and [`Canvas`] for drawing straight into the scene.
use crate::ui::{Axis, LayoutCx, PaintCx, Size, Widget};
use std::{rc::Rc, sync::Arc};
use thornyui::{Bounds, Icon, Image, Rgba, Scene, Theme, geometry::coordinate};

/// A monochrome icon in the theme's text color or a color of its own.
pub struct IconView {
    icon: Icon,
    size: f32,
    color: Option<Rgba>,
}

/// `icon`, such as a [`Glyph`](thornyui::Glyph) or an application [`Icon`], `size` logical
/// pixels square.
pub fn icon(icon: impl Into<Icon>, size: f32) -> IconView {
    IconView {
        icon: icon.into(),
        size: if size.is_finite() {
            size.max(1.0)
        } else {
            16.0
        },
        color: None,
    }
}

impl IconView {
    /// Draws the icon in `color` instead of the theme's primary text color.
    #[must_use]
    pub const fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
        self
    }
}

impl<M> Widget<M> for IconView {
    fn measure(&mut self, _: &mut LayoutCx<'_>, available: Size) -> Size {
        let side = self.size.min(available.width).min(available.height);
        Size::new(side, side)
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let bounds = cx.bounds();
        let color = self.color.unwrap_or(cx.theme().text_primary);
        let (scene, glyphs) = cx.scene_and_glyphs();
        let logical = self.size.min(bounds.width).min(bounds.height);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "icon sizes are small and scale factors positive"
        )]
        let physical = (logical * scene.scale()).ceil() as u32;
        if let Some(mask) = glyphs.icon(self.icon, physical.max(1)) {
            scene.mask(centered(bounds, logical, logical), &mask, color);
        } else {
            log::warn!("icon {} does not parse", self.icon.name());
        }
    }

    fn kind(&self) -> &'static str {
        "icon"
    }
}

/// How an image fills bounds of another shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    /// The whole image, as large as fits, centered.
    #[default]
    Contain,
    /// The bounds covered, cutting off what overflows.
    Cover,
    /// Stretched to the bounds, ignoring the image's proportions.
    Fill,
}

/// An image in its own colors.
pub struct ImageView {
    image: Arc<Image>,
    size: Option<Size>,
    fit: Fit,
    radius: f32,
}

/// `image`, by default as large as its pixels at the window's scale.
pub fn image(image: Arc<Image>) -> ImageView {
    ImageView {
        image,
        size: None,
        fit: Fit::Contain,
        radius: 0.0,
    }
}

impl ImageView {
    /// Shows the image in a box of `width` × `height` logical pixels.
    #[must_use]
    pub const fn size(mut self, width: f32, height: f32) -> Self {
        self.size = Some(Size::new(width, height));
        self
    }

    /// How the image fills its box.
    #[must_use]
    pub const fn fit(mut self, fit: Fit) -> Self {
        self.fit = fit;
        self
    }

    /// Rounds the image's corners to `radius`.
    #[must_use]
    pub const fn rounded(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }
}

impl<M> Widget<M> for ImageView {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let natural = self.size.unwrap_or_else(|| {
            let scale = cx.scale();
            Size::new(
                coordinate(self.image.width()) / scale,
                coordinate(self.image.height()) / scale,
            )
        });
        Size::new(
            natural.width.min(available.width),
            natural.height.min(available.height),
        )
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let bounds = cx.bounds();
        let (width, height) = (
            coordinate(self.image.width()),
            coordinate(self.image.height()),
        );
        let drawn = match self.fit {
            Fit::Fill => bounds,
            Fit::Contain | Fit::Cover => {
                let (across, down) = (bounds.width / width, bounds.height / height);
                let scale = if self.fit == Fit::Contain {
                    across.min(down)
                } else {
                    across.max(down)
                };
                centered(bounds, width * scale, height * scale)
            }
        };
        let scene = cx.scene();
        scene.push_rounded_clip(bounds, self.radius);
        scene.image(drawn, &self.image, 1.0);
        scene.pop_clip();
    }

    fn kind(&self) -> &'static str {
        "image"
    }
}

/// A painter for a [`Canvas`]: draws into the scene within the canvas's bounds.
pub type Painter = dyn Fn(&mut Scene, Bounds, &Theme);

/// A widget that draws whatever its painter draws, such as a chart or a custom control.
/// It fills the space it is given on axes it flexes along, and otherwise takes its size.
pub struct Canvas {
    size: Size,
    painter: Rc<Painter>,
}

/// A canvas of `width` × `height` logical pixels drawn by `painter`. A zero side flexes to fill
/// the space along that axis.
pub fn canvas(
    width: f32,
    height: f32,
    painter: impl Fn(&mut Scene, Bounds, &Theme) + 'static,
) -> Canvas {
    Canvas {
        size: Size::new(width.max(0.0), height.max(0.0)),
        painter: Rc::new(painter),
    }
}

impl<M> Widget<M> for Canvas {
    fn measure(&mut self, _: &mut LayoutCx<'_>, available: Size) -> Size {
        Size::new(
            self.size.width.min(available.width),
            self.size.height.min(available.height),
        )
    }

    fn flex(&self, axis: Axis) -> f32 {
        let side = match axis {
            Axis::Horizontal => self.size.width,
            Axis::Vertical => self.size.height,
        };
        if side <= 0.0 { 1.0 } else { 0.0 }
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let bounds = cx.bounds();
        let theme = cx.theme();
        let scene = cx.scene();
        scene.push_clip(bounds);
        (self.painter)(scene, bounds, theme);
        scene.pop_clip();
    }

    fn kind(&self) -> &'static str {
        "canvas"
    }
}

/// A `width` × `height` box centered in `bounds`.
fn centered(bounds: Bounds, width: f32, height: f32) -> Bounds {
    Bounds::new(
        bounds.x + (bounds.width - width) / 2.0,
        bounds.y + (bounds.height - height) / 2.0,
        width,
        height,
    )
}

//! Straight-alpha sRGB colors.

/// A straight-alpha sRGB color with channels from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rgba {
    /// Red channel.
    pub red: f32,
    /// Green channel.
    pub green: f32,
    /// Blue channel.
    pub blue: f32,
    /// Opacity; 0 is transparent.
    pub alpha: f32,
}

impl Rgba {
    /// Fully transparent black.
    pub const TRANSPARENT: Self = Self {
        red: 0.0,
        green: 0.0,
        blue: 0.0,
        alpha: 0.0,
    };

    /// The channels as 8-bit values, clamped to 0..=1 first.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "channels are clamped to 0..=1 before scaling"
    )]
    pub fn to_bytes(self) -> [u8; 4] {
        let byte = |channel: f32| (channel.clamp(0.0, 1.0) * 255.0).round() as u8;
        [
            byte(self.red),
            byte(self.green),
            byte(self.blue),
            byte(self.alpha),
        ]
    }

    /// The channels in red, green, blue, alpha order.
    pub const fn to_array(self) -> [f32; 4] {
        [self.red, self.green, self.blue, self.alpha]
    }
}

/// A color from `0xRRGGBBAA`.
pub const fn rgba(hex: u32) -> Rgba {
    #[expect(
        clippy::cast_precision_loss,
        reason = "the masked channel is at most 255, exact in f32"
    )]
    const fn channel(hex: u32, shift: u32) -> f32 {
        ((hex >> shift) & 0xff) as f32 / 255.0
    }
    Rgba {
        red: channel(hex, 24),
        green: channel(hex, 16),
        blue: channel(hex, 8),
        alpha: channel(hex, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colors_round_trip_through_bytes() {
        assert_eq!(rgba(0x1c2b_3a4d).to_bytes(), [0x1c, 0x2b, 0x3a, 0x4d]);
        assert_eq!(rgba(0xffff_ffff).to_array(), [1.0; 4]);
        assert_eq!(Rgba::TRANSPARENT.to_bytes(), [0; 4]);
    }
}

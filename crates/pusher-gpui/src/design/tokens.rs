//! Design tokens for the Pusher UI.
//! Values mirror the owner's active Gentle Shell theme "Rosefall Pink"
//! (rosefall-pink.json) so the app feels like the same product.

use gpui::{Hsla, Rgba, rgb, rgba};

pub const BG: u32 = 0x060406;
pub const TEXT: u32 = 0xf7eaf0;
pub const ACCENT: u32 = 0xf65e9f;
pub const ACCENT_STRONG: u32 = 0xff718f;

/// Secondary hues used to tell accounts and statuses apart.
pub const LILAC: u32 = 0xc4a3f5;
pub const PEACH: u32 = 0xffbf9b;
pub const MINT: u32 = 0x8fe3b0;
pub const SKY_BLUE: u32 = 0x9ec9ff;

/// Gentle Shell chrome, sampled from the live app.
pub const CANVAS: u32 = 0x040304;
pub const PANEL: u32 = 0x060406;
pub const PANEL_BORDER: u32 = 0x292729;
pub const ROW_ACTIVE: u32 = 0x220c17;
pub const FIELD: u32 = 0x080508;
pub const SURFACE: u32 = 0x0f080c;
pub const LABEL: u32 = 0x7d6974;
pub const ICON_IDLE: u32 = 0xc94d82;
pub const WARN: u32 = 0xc39458;

pub use crate::layout::{GAP, RAIL_W};
pub const PANEL_RADIUS: f32 = 10.0;
pub const TOP_H: f32 = 42.0;

/// Hex color with an alpha byte.
pub fn hex_a(hex: u32, alpha: u8) -> Rgba {
    rgba((hex << 8) | alpha as u32)
}

/// White tint with an alpha byte (0..=255), used for translucent glass panes.
pub fn tint(alpha: u8) -> Rgba {
    rgba(0xffffff00 | alpha as u32)
}

/// Text at reduced opacity, same hue as the theme text.
pub fn muted(alpha: f32) -> Rgba {
    let mut c: Hsla = rgb(TEXT).into();
    c.a = alpha;
    c.into()
}

/// Mix two hex colors (`t` = 0 gives `a`) with a constant alpha.
pub fn mix_hex(a: u32, b: u32, t: f32, alpha: f32) -> Rgba {
    let ch = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xff) as f32, ((b >> shift) & 0xff) as f32);
        (x + (y - x) * t) / 255.0
    };
    Rgba {
        r: ch(16),
        g: ch(8),
        b: ch(0),
        a: alpha,
    }
}

/// Petal colors from the Rosefall Pink scene (body, unused shadow, highlight).
pub const PETAL_SHADES: [(u32, u32); 3] = [(0xa95878, 0xbd728e), (0xdc759e, 0xf195b5), (0xf5a1be, 0xffd0df)];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_matches_gentle_shell_chrome() {
        assert_eq!(BG, 0x060406);
        assert_eq!(TEXT, 0xf7eaf0);
        assert_eq!(ACCENT, 0xf65e9f);
        assert_eq!(CANVAS, 0x040304);
        assert_eq!(PANEL_BORDER, 0x292729);
    }

    #[test]
    fn tint_packs_white_with_alpha() {
        let c = tint(0x14);
        assert!((c.a - 0x14 as f32 / 255.0).abs() < 0.01);
        assert!((c.r - 1.0).abs() < 0.001 && (c.g - 1.0).abs() < 0.001 && (c.b - 1.0).abs() < 0.001);
    }

    #[test]
    fn muted_keeps_text_hue_and_sets_alpha() {
        let c = muted(0.6);
        assert!((c.a - 0.6).abs() < 0.01);
    }

    #[test]
    fn mix_hex_interpolates_channels() {
        let c = mix_hex(0x000000, 0xff0000, 0.5, 0.8);
        assert!((c.r - 0.5).abs() < 0.01 && c.g == 0.0 && (c.a - 0.8).abs() < 1e-6);
    }
}

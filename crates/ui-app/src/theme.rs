use std::f32::consts::{FRAC_PI_2, PI};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{
    Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Frame,
    IconData, Margin, Painter, Pos2, Rect, Response, RichText, Shape, Stroke, StrokeKind, Style,
    TextStyle, Ui, Vec2, Visuals, pos2,
};
use serde::{Deserialize, Serialize};

// ============================================================================
// Obsidian Studio Dark Base Constants
// ============================================================================

/// Deep obsidian main canvas (`#0D0E12`).
pub const BG_CANVAS: Color32 = Color32::from_rgb(0x0D, 0x0E, 0x12);
/// Sidebar & bottom player bar chrome (`#13151B`).
pub const BG_CHROME: Color32 = Color32::from_rgb(0x13, 0x15, 0x1B);
/// Cards, inputs, modals (`#1A1D25`).
pub const BG_SURFACE: Color32 = Color32::from_rgb(0x1A, 0x1D, 0x25);
/// Elevated / hovered cards (`#232734`).
pub const BG_ELEVATED: Color32 = Color32::from_rgb(0x23, 0x27, 0x34);
/// Subtle hairlines & hover fills (`#262B37`).
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(0x26, 0x2B, 0x37);
/// Emphasized borders (`#363D4E`).
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x36, 0x3D, 0x4E);

/// Default crimson-coral accent (`#FF3B5C`).
pub const ACCENT: Color32 = Color32::from_rgb(0xFF, 0x3B, 0x5C);
/// Bright hover accent (`#FF5C78`).
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0xFF, 0x5C, 0x78);
/// Soft translucent-feel crimson pill fill.
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0x3B, 0x16, 0x20);

/// Primary crisp ink (`#F4F5F7`).
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xF4, 0xF5, 0xF7);
/// Secondary legible ink (`#A2AAB9`).
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xA2, 0xAA, 0xB9);
/// Muted metadata ink (`#6B7487`).
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x6B, 0x74, 0x87);

/// Dark high-contrast foreground for bright accent buttons (`#0E0F12`).
pub const INK_DARK: Color32 = Color32::from_rgb(0x0E, 0x0F, 0x12);

/// Semantic status colors.
pub const WARNING: Color32 = Color32::from_rgb(0xFB, 0xBF, 0x24);
pub const DANGER: Color32 = Color32::from_rgb(0xF8, 0x71, 0x71);

// ============================================================================
// Layout Metrics
// ============================================================================

pub const SIDEBAR_WIDTH: f32 = 224.0;
pub const PLAYER_BAR_HEIGHT: f32 = 86.0;
pub const CARD_RADIUS: u8 = 10;
pub const PILL_RADIUS: u8 = 18;
pub const PANEL_RADIUS: u8 = 12;

// ============================================================================
// Color Math (RGB <-> HSL, Blending, WCAG Relative Luminance)
// ============================================================================

/// Linearly blends two opaque RGB colors by `t` in `[0.0, 1.0]`.
#[inline]
pub fn blend_rgb(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color32::from_rgb(
        (a.r() as f32 * inv + b.r() as f32 * t).round().clamp(0.0, 255.0) as u8,
        (a.g() as f32 * inv + b.g() as f32 * t).round().clamp(0.0, 255.0) as u8,
        (a.b() as f32 * inv + b.b() as f32 * t).round().clamp(0.0, 255.0) as u8,
    )
}

/// Linearly interpolates two `Color32` values including alpha (in unmultiplied RGBA space).
#[inline]
pub fn lerp_rgba(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let [ar, ag, ab, aa] = a.to_srgba_unmultiplied();
    let [br, bg, bb, ba] = b.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(
        (ar as f32 * inv + br as f32 * t).round().clamp(0.0, 255.0) as u8,
        (ag as f32 * inv + bg as f32 * t).round().clamp(0.0, 255.0) as u8,
        (ab as f32 * inv + bb as f32 * t).round().clamp(0.0, 255.0) as u8,
        (aa as f32 * inv + ba as f32 * t).round().clamp(0.0, 255.0) as u8,
    )
}

/// Returns `c` with its alpha replaced by `alpha` (`0..=255`, unmultiplied).
#[inline]
pub fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

/// Converts sRGB bytes `(r, g, b)` to HSL `(hue_deg [0, 360), sat [0, 1], light [0, 1])`.
pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;

    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let l = (max + min) * 0.5;

    if delta < 1e-6 {
        return (0.0, 0.0, l);
    }

    let s = delta / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
    let mut h = if (max - rf).abs() < 1e-6 {
        ((gf - bf) / delta) % 6.0
    } else if (max - gf).abs() < 1e-6 {
        (bf - rf) / delta + 2.0
    } else {
        (rf - gf) / delta + 4.0
    } * 60.0;

    if h < 0.0 {
        h += 360.0;
    }

    (h % 360.0, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

/// Converts HSL `(hue_deg [0, 360), sat [0, 1], light [0, 1])` to opaque sRGB `Color32`.
pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> Color32 {
    let h = ((h % 360.0) + 360.0) % 360.0;
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);

    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;

    let (r1, g1, b1) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    Color32::from_rgb(
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

/// WCAG 2.1 relative luminance in `[0.0, 1.0]` for an sRGB color.
pub fn relative_luminance(c: Color32) -> f32 {
    #[inline]
    fn lin(ch: u8) -> f32 {
        let s = ch as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// Returns crisp `#FFFFFF` or `#0E0F12` foreground guaranteed to pop on `bg`.
pub fn contrast_foreground(bg: Color32) -> Color32 {
    // Threshold 0.28 keeps pure white on deep/medium saturated accents (crimson, indigo, violet)
    // with >= 3.2:1 UI contrast, while switching to obsidian ink on bright amber/emerald/cyan (>= 6.4:1).
    if relative_luminance(bg) > 0.28 {
        INK_DARK
    } else {
        Color32::WHITE
    }
}

// ============================================================================
// Album-Art Dominant Color Palette & Smooth Animated DynamicTheme
// ============================================================================

/// Complete album-art-matched dark studio palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlbumPalette {
    /// Vivid clamped dominant accent matching the album cover's primary hue.
    pub primary: Color32,
    /// Brighter hover variant of `primary`.
    pub primary_hover: Color32,
    /// Soft dark pill fill infused with `primary`.
    pub primary_soft: Color32,
    /// Harmonious secondary / analogous companion accent.
    pub secondary: Color32,
    /// Translucent radial ambient wash tint derived from `primary`.
    pub glow: Color32,
    /// Deep obsidian canvas infused ~12% with `primary`.
    pub bg_canvas: Color32,
    /// Sidebar / player bar chrome infused ~9% with `primary`.
    pub bg_sidebar: Color32,
    /// Card / input surface infused ~8.5% with `primary`.
    pub bg_surface: Color32,
    /// Hovered / elevated surface infused ~12% with `primary`.
    pub bg_hover: Color32,
    /// Subtle hairline border infused ~15% with `primary`.
    pub border_subtle: Color32,
    /// Emphasized border infused ~22% with `primary`.
    pub border_strong: Color32,
    /// WCAG-checked foreground (`#FFFFFF` or `#0E0F12`) for text/icons on `primary`.
    pub on_primary: Color32,
}

impl Default for AlbumPalette {
    fn default() -> Self {
        Self::default_studio()
    }
}

impl AlbumPalette {
    /// Default studio obsidian + crimson-coral palette (used when idle or Obsidian Crimson style).
    pub const fn default_studio() -> Self {
        Self {
            primary: ACCENT,
            primary_hover: ACCENT_HOVER,
            primary_soft: ACCENT_SOFT,
            secondary: Color32::from_rgb(0xFF, 0x7A, 0x66),
            glow: Color32::from_rgba_premultiplied(50, 12, 18, 50),
            bg_canvas: BG_CANVAS,
            bg_sidebar: BG_CHROME,
            bg_surface: BG_SURFACE,
            bg_hover: BG_ELEVATED,
            border_subtle: BORDER_SUBTLE,
            border_strong: BORDER_STRONG,
            on_primary: Color32::WHITE,
        }
    }

    /// Genuine Pitch Black / dark monochrome palette for black or very dark album covers.
    pub const fn pitch_black() -> Self {
        Self {
            primary: Color32::from_rgb(0xE6, 0xE8, 0xEF),
            primary_hover: Color32::WHITE,
            primary_soft: Color32::from_rgb(0x1B, 0x1C, 0x24),
            secondary: Color32::from_rgb(0x9E, 0xA4, 0xB4),
            glow: Color32::from_rgba_premultiplied(24, 25, 28, 28),
            bg_canvas: Color32::from_rgb(0x04, 0x04, 0x06),
            bg_sidebar: Color32::from_rgb(0x09, 0x09, 0x0D),
            bg_surface: Color32::from_rgb(0x11, 0x11, 0x17),
            bg_hover: Color32::from_rgb(0x1A, 0x1A, 0x22),
            border_subtle: Color32::from_rgb(0x20, 0x20, 0x2A),
            border_strong: Color32::from_rgb(0x32, 0x32, 0x40),
            on_primary: Color32::from_rgb(0x07, 0x07, 0x0A),
        }
    }

    /// True AMOLED Pitch Black preset (`#000000` canvas, `#08080A` chrome, crisp white accent).
    pub const fn amoled_pitch_black() -> Self {
        Self {
            primary: Color32::from_rgb(0xF2, 0xF4, 0xF8),
            primary_hover: Color32::WHITE,
            primary_soft: Color32::from_rgb(0x19, 0x1A, 0x20),
            secondary: Color32::from_rgb(0xA6, 0xAC, 0xBA),
            glow: Color32::from_rgba_premultiplied(20, 21, 24, 24),
            bg_canvas: Color32::from_rgb(0x00, 0x00, 0x00),
            bg_sidebar: Color32::from_rgb(0x08, 0x08, 0x0A),
            bg_surface: Color32::from_rgb(0x10, 0x10, 0x14),
            bg_hover: Color32::from_rgb(0x19, 0x19, 0x1F),
            border_subtle: Color32::from_rgb(0x1F, 0x1F, 0x27),
            border_strong: Color32::from_rgb(0x30, 0x30, 0x3C),
            on_primary: Color32::from_rgb(0x05, 0x05, 0x07),
        }
    }

    /// Sleek Graphite Platinum dark-studio palette for light/white/silver monochrome covers.
    pub const fn graphite_platinum() -> Self {
        Self {
            primary: Color32::from_rgb(0xD4, 0xD8, 0xE4),
            primary_hover: Color32::from_rgb(0xEC, 0xEF, 0xF7),
            primary_soft: Color32::from_rgb(0x23, 0x27, 0x32),
            secondary: Color32::from_rgb(0x9A, 0xA3, 0xB8),
            glow: Color32::from_rgba_premultiplied(32, 34, 40, 36),
            bg_canvas: Color32::from_rgb(0x0D, 0x0E, 0x12),
            bg_sidebar: Color32::from_rgb(0x13, 0x15, 0x1B),
            bg_surface: Color32::from_rgb(0x1B, 0x1E, 0x26),
            bg_hover: Color32::from_rgb(0x25, 0x29, 0x34),
            border_subtle: Color32::from_rgb(0x2B, 0x30, 0x3D),
            border_strong: Color32::from_rgb(0x3F, 0x46, 0x57),
            on_primary: Color32::from_rgb(0x0B, 0x0C, 0x10),
        }
    }

    /// Synthesizes a cohesive, dark-studio-tuned palette from extracted `primary` and `secondary` hues.
    #[allow(dead_code)]
    pub fn from_primary(primary: Color32, secondary: Color32) -> Self {
        Self::from_primary_with_mood(primary, secondary, 0.0)
    }

    /// Synthesizes a dark-studio palette with optional `darkness` mood (`0.0..=1.0`) for moody covers.
    pub fn from_primary_with_mood(primary: Color32, secondary: Color32, darkness: f32) -> Self {
        let d = darkness.clamp(0.0, 1.0);
        let (ph, ps, pl) = rgb_to_hsl(primary.r(), primary.g(), primary.b());
        let primary_hover = hsl_to_rgb(ph, (ps + 0.04).min(0.95), (pl + 0.075).min(0.78));

        let base_canvas = blend_rgb(BG_CANVAS, Color32::from_rgb(0x06, 0x07, 0x0A), d * 0.72);
        let base_chrome = blend_rgb(BG_CHROME, Color32::from_rgb(0x0B, 0x0C, 0x10), d * 0.65);
        let base_surface = blend_rgb(BG_SURFACE, Color32::from_rgb(0x12, 0x14, 0x1B), d * 0.55);
        let base_elevated = blend_rgb(BG_ELEVATED, Color32::from_rgb(0x1A, 0x1D, 0x26), d * 0.45);

        let bg_canvas = blend_rgb(base_canvas, primary, 0.12 + d * 0.035);
        let bg_sidebar = blend_rgb(base_chrome, primary, 0.09 + d * 0.02);
        let bg_surface = blend_rgb(base_surface, primary, 0.085 + d * 0.015);
        let bg_hover = blend_rgb(base_elevated, primary, 0.125 + d * 0.015);
        let border_subtle = blend_rgb(BORDER_SUBTLE, primary, 0.16);
        let border_strong = blend_rgb(BORDER_STRONG, primary, 0.24);
        let primary_soft = blend_rgb(bg_canvas, primary, 0.24);
        let glow = with_alpha(primary, 52);
        let on_primary = contrast_foreground(primary);

        Self {
            primary,
            primary_hover,
            primary_soft,
            secondary,
            glow,
            bg_canvas,
            bg_sidebar,
            bg_surface,
            bg_hover,
            border_subtle,
            border_strong,
            on_primary,
        }
    }

    /// Smoothly interpolates between two `AlbumPalette`s by `t` in `[0.0, 1.0]`.
    pub fn lerp(a: Self, b: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let primary = blend_rgb(a.primary, b.primary, t);
        Self {
            primary,
            primary_hover: blend_rgb(a.primary_hover, b.primary_hover, t),
            primary_soft: blend_rgb(a.primary_soft, b.primary_soft, t),
            secondary: blend_rgb(a.secondary, b.secondary, t),
            glow: lerp_rgba(a.glow, b.glow, t),
            bg_canvas: blend_rgb(a.bg_canvas, b.bg_canvas, t),
            bg_sidebar: blend_rgb(a.bg_sidebar, b.bg_sidebar, t),
            bg_surface: blend_rgb(a.bg_surface, b.bg_surface, t),
            bg_hover: blend_rgb(a.bg_hover, b.bg_hover, t),
            border_subtle: blend_rgb(a.border_subtle, b.border_subtle, t),
            border_strong: blend_rgb(a.border_strong, b.border_strong, t),
            on_primary: contrast_foreground(primary),
        }
    }

    /// Convenience helper: `primary` with custom unmultiplied alpha.
    #[inline]
    pub fn primary_alpha(&self, alpha: u8) -> Color32 {
        with_alpha(self.primary, alpha)
    }

    /// Convenience helper: `secondary` with custom unmultiplied alpha.
    #[inline]
    pub fn secondary_alpha(&self, alpha: u8) -> Color32 {
        with_alpha(self.secondary, alpha)
    }
}

// ============================================================================
// User-Selectable Theme Styles & Persistent Settings (`settings.json`)
// ============================================================================

/// User-selectable color theme style (Auto album-art adaptation or locked studio preset).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeStyle {
    #[default]
    AutoAlbum,
    PitchBlack,
    Monochrome,
    ObsidianCrimson,
    MidnightBlue,
    EmeraldNight,
    WarmAmber,
    VioletSynth,
    RoseQuartz,
    TealWave,
}

impl ThemeStyle {
    pub const ALL: &'static [Self] = &[
        Self::AutoAlbum,
        Self::PitchBlack,
        Self::Monochrome,
        Self::ObsidianCrimson,
        Self::MidnightBlue,
        Self::EmeraldNight,
        Self::WarmAmber,
        Self::VioletSynth,
        Self::RoseQuartz,
        Self::TealWave,
    ];

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::AutoAlbum => "Auto (Album Art)",
            Self::PitchBlack => "Pitch Black (AMOLED)",
            Self::Monochrome => "Graphite Mono",
            Self::ObsidianCrimson => "Obsidian Crimson",
            Self::MidnightBlue => "Midnight Cobalt",
            Self::EmeraldNight => "Emerald Night",
            Self::WarmAmber => "Warm Amber",
            Self::VioletSynth => "Violet Synth",
            Self::RoseQuartz => "Rose Quartz",
            Self::TealWave => "Teal Wave",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::AutoAlbum => "Auto",
            Self::PitchBlack => "Pitch Black",
            Self::Monochrome => "Mono",
            Self::ObsidianCrimson => "Crimson",
            Self::MidnightBlue => "Cobalt",
            Self::EmeraldNight => "Emerald",
            Self::WarmAmber => "Amber",
            Self::VioletSynth => "Violet",
            Self::RoseQuartz => "Rose",
            Self::TealWave => "Teal",
        }
    }

    /// Returns `(canvas_or_ring_color, primary_dot_color)` for crisp swatch previews.
    pub const fn swatch_colors(self) -> (Color32, Color32) {
        match self {
            Self::AutoAlbum => (
                Color32::from_rgb(0x46, 0x7A, 0xFF),
                Color32::from_rgb(0xFF, 0x3B, 0x5C),
            ),
            Self::PitchBlack => (
                Color32::from_rgb(0x00, 0x00, 0x00),
                Color32::from_rgb(0xF2, 0xF4, 0xF8),
            ),
            Self::Monochrome => (
                Color32::from_rgb(0x13, 0x15, 0x1B),
                Color32::from_rgb(0xD4, 0xD8, 0xE4),
            ),
            Self::ObsidianCrimson => (BG_CANVAS, ACCENT),
            Self::MidnightBlue => (
                Color32::from_rgb(0x0A, 0x10, 0x22),
                Color32::from_rgb(0x46, 0x7A, 0xFF),
            ),
            Self::EmeraldNight => (
                Color32::from_rgb(0x08, 0x18, 0x14),
                Color32::from_rgb(0x1E, 0xD7, 0x96),
            ),
            Self::WarmAmber => (
                Color32::from_rgb(0x18, 0x11, 0x08),
                Color32::from_rgb(0xF5, 0xA6, 0x2E),
            ),
            Self::VioletSynth => (
                Color32::from_rgb(0x12, 0x0C, 0x1E),
                Color32::from_rgb(0x9C, 0x5C, 0xFF),
            ),
            Self::RoseQuartz => (
                Color32::from_rgb(0x1A, 0x0D, 0x16),
                Color32::from_rgb(0xF4, 0x5B, 0x9C),
            ),
            Self::TealWave => (
                Color32::from_rgb(0x08, 0x16, 0x1A),
                Color32::from_rgb(0x18, 0xC4, 0xD8),
            ),
        }
    }

    /// Returns `Some(palette)` for locked presets, or `None` for `AutoAlbum`.
    pub fn preset_palette(self) -> Option<AlbumPalette> {
        match self {
            Self::AutoAlbum => None,
            Self::PitchBlack => Some(AlbumPalette::amoled_pitch_black()),
            Self::Monochrome => Some(AlbumPalette::graphite_platinum()),
            Self::ObsidianCrimson => Some(AlbumPalette::default_studio()),
            Self::MidnightBlue => Some(AlbumPalette::from_primary_with_mood(
                Color32::from_rgb(0x46, 0x7A, 0xFF),
                Color32::from_rgb(0x7B, 0x61, 0xFF),
                0.35,
            )),
            Self::EmeraldNight => Some(AlbumPalette::from_primary_with_mood(
                Color32::from_rgb(0x1E, 0xD7, 0x96),
                Color32::from_rgb(0x28, 0xB8, 0xD8),
                0.35,
            )),
            Self::WarmAmber => Some(AlbumPalette::from_primary_with_mood(
                Color32::from_rgb(0xF5, 0xA6, 0x2E),
                Color32::from_rgb(0xFF, 0x6B, 0x4A),
                0.30,
            )),
            Self::VioletSynth => Some(AlbumPalette::from_primary_with_mood(
                Color32::from_rgb(0x9C, 0x5C, 0xFF),
                Color32::from_rgb(0xE0, 0x52, 0xC8),
                0.35,
            )),
            Self::RoseQuartz => Some(AlbumPalette::from_primary_with_mood(
                Color32::from_rgb(0xF4, 0x5B, 0x9C),
                Color32::from_rgb(0xFF, 0x8A, 0xB8),
                0.25,
            )),
            Self::TealWave => Some(AlbumPalette::from_primary_with_mood(
                Color32::from_rgb(0x18, 0xC4, 0xD8),
                Color32::from_rgb(0x2A, 0xE6, 0xB2),
                0.35,
            )),
        }
    }
}

const fn default_true() -> bool {
    true
}

fn default_volume() -> f32 {
    0.85
}

/// Minimum supported user UI scale factor (`85%`).
pub const UI_SCALE_MIN: f32 = 0.85;
/// Maximum supported user UI scale factor (`150%`).
pub const UI_SCALE_MAX: f32 = 1.50;
/// Default UI scale factor (`100%`).
pub const UI_SCALE_DEFAULT: f32 = 1.0;
/// Discrete UI scale presets offered in Settings and keyboard zoom steps.
pub const UI_SCALE_PRESETS: &[f32] = &[0.90, 1.00, 1.15, 1.25, 1.40, 1.50];

pub const fn default_ui_scale() -> f32 {
    UI_SCALE_DEFAULT
}

/// Clamps a UI scale factor into `[0.85, 1.50]`, rejecting NaN/infinite values back to `1.0`.
pub fn clamp_ui_scale(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(UI_SCALE_MIN, UI_SCALE_MAX)
    } else {
        UI_SCALE_DEFAULT
    }
}

/// Steps `current` up (`delta > 0`) or down (`delta < 0`) across `UI_SCALE_PRESETS`.
pub fn step_ui_scale(current: f32, delta: i32) -> f32 {
    let cur = clamp_ui_scale(current);
    if delta > 0 {
        UI_SCALE_PRESETS
            .iter()
            .copied()
            .find(|&p| p > cur + 0.005)
            .unwrap_or_else(|| {
                let max_preset = *UI_SCALE_PRESETS.last().unwrap_or(&UI_SCALE_MAX);
                cur.max(max_preset)
            })
    } else if delta < 0 {
        UI_SCALE_PRESETS
            .iter()
            .rev()
            .copied()
            .find(|&p| p < cur - 0.005)
            .unwrap_or_else(|| {
                let min_preset = *UI_SCALE_PRESETS.first().unwrap_or(&UI_SCALE_MIN);
                cur.min(min_preset)
            })
    } else {
        cur
    }
}

/// Formats a UI scale factor as a clean integer percentage string (e.g. `"125%"`).
pub fn format_ui_scale_percent(scale: f32) -> String {
    format!("{}%", (clamp_ui_scale(scale) * 100.0).round() as u32)
}

/// Persisted user UI & playback preferences saved in `<config_dir>/settings.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default)]
    pub theme_style: ThemeStyle,
    #[serde(default = "default_ui_scale")]
    pub ui_scale: f32,
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    #[serde(default = "default_true")]
    pub animations_enabled: bool,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub launch_at_login: bool,
    #[serde(default = "default_true")]
    pub autoplay_radio: bool,
    #[serde(default = "default_true")]
    pub remember_volume: bool,
    #[serde(default = "default_volume")]
    pub saved_volume: f32,
    #[serde(default)]
    pub saved_muted: bool,
    #[serde(default)]
    pub audio_quality: ytm_core::AudioQuality,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_style: ThemeStyle::default(),
            ui_scale: UI_SCALE_DEFAULT,
            close_to_tray: true,
            animations_enabled: true,
            auto_check_updates: true,
            launch_at_login: false,
            autoplay_radio: true,
            remember_volume: true,
            saved_volume: 0.85,
            saved_muted: false,
            audio_quality: ytm_core::AudioQuality::Auto,
        }
    }
}

impl AppSettings {
    /// Returns a sanitized volume value in `[0.0, 1.0]`, falling back to `0.85` if non-finite.
    pub fn sanitized_volume(&self) -> f32 {
        if self.saved_volume.is_finite() {
            self.saved_volume.clamp(0.0, 1.0)
        } else {
            default_volume()
        }
    }

    /// Returns a sanitized UI scale value in `[0.85, 1.50]`, falling back to `1.0` if non-finite.
    pub fn sanitized_ui_scale(&self) -> f32 {
        clamp_ui_scale(self.ui_scale)
    }
}

/// Returns `<config_dir>/settings.json`.
pub fn settings_file_path() -> Option<PathBuf> {
    ytm_api::auth::config_dir()
        .ok()
        .map(|dir| dir.join("settings.json"))
}

/// Loads `AppSettings` from disk, returning defaults if missing or invalid.
pub fn load_settings() -> AppSettings {
    let Some(path) = settings_file_path() else {
        return AppSettings::default();
    };
    load_settings_from_path(&path)
}

/// Loads `AppSettings` from an explicit path, returning defaults on error.
pub fn load_settings_from_path(path: &Path) -> AppSettings {
    let mut settings: AppSettings = match std::fs::read_to_string(path) {
        Ok(content) => serde_json::from_str(&content).unwrap_or_default(),
        Err(_) => AppSettings::default(),
    };
    settings.ui_scale = settings.sanitized_ui_scale();
    settings
}

/// Saves `AppSettings` atomically to `<config_dir>/settings.json`.
pub fn save_settings(settings: &AppSettings) {
    let Some(path) = settings_file_path() else {
        return;
    };
    if let Err(err) = save_settings_to_path(&path, settings) {
        tracing::warn!(error = %err, "failed to save settings.json");
    }
}

/// Saves `AppSettings` atomically to an explicit path.
pub fn save_settings_to_path(path: &Path, settings: &AppSettings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json.as_bytes())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Manages smooth 400ms album-art color morphing with ZERO idle/minimized repaints once settled.
pub struct DynamicTheme {
    pub current: AlbumPalette,
    start: AlbumPalette,
    target: AlbumPalette,
    source_key: Option<String>,
    transition_started: Option<Instant>,
    transition_duration: Duration,
    last_applied: Option<AlbumPalette>,
}

impl Default for DynamicTheme {
    fn default() -> Self {
        let base = AlbumPalette::default_studio();
        Self {
            current: base,
            start: base,
            target: base,
            source_key: None,
            transition_started: None,
            transition_duration: Duration::from_millis(400),
            last_applied: None,
        }
    }
}

impl DynamicTheme {
    /// Updates the desired palette target. Starts a 400ms ease-out morph unless `instant` is true.
    pub fn set_target(&mut self, source_key: Option<&str>, target: AlbumPalette, instant: bool) {
        if self.source_key.as_deref() == source_key && self.target == target {
            return;
        }
        self.source_key = source_key.map(str::to_owned);
        self.target = target;

        if instant || self.current == target {
            self.start = target;
            self.current = target;
            self.transition_started = None;
        } else {
            self.start = self.current;
            self.transition_started = Some(Instant::now());
        }
    }

    /// Advances active color transition and syncs `egui::Visuals` only when the palette changed.
    /// Returns `true` if still transitioning and the window is visible (caller should repaint).
    pub fn tick(&mut self, ctx: &egui::Context, minimized: bool) -> bool {
        if let Some(started) = self.transition_started {
            let elapsed = started.elapsed().as_secs_f32();
            let dur = self.transition_duration.as_secs_f32().max(0.001);
            let raw_t = (elapsed / dur).clamp(0.0, 1.0);
            if raw_t >= 1.0 {
                self.current = self.target;
                self.transition_started = None;
            } else {
                // Smooth cubic ease-out
                let eased = 1.0 - (1.0 - raw_t).powi(3);
                self.current = AlbumPalette::lerp(self.start, self.target, eased);
            }
        }

        if self.last_applied != Some(self.current) {
            apply_palette_visuals(ctx, &self.current);
            self.last_applied = Some(self.current);
        }

        self.transition_started.is_some() && !minimized
    }

    /// True while a palette crossfade is actively running.
    pub fn is_transitioning(&self) -> bool {
        self.transition_started.is_some()
    }
}

// ============================================================================
// Context Styling & Dynamic Visuals Application
// ============================================================================

/// Configure egui visuals, typography, spacing, and Unicode fallback fonts.
pub fn configure_context(ctx: &egui::Context) {
    install_system_fonts(ctx);

    let default_palette = AlbumPalette::default_studio();
    let mut style = Style {
        visuals: studio_visuals(&default_palette),
        text_styles: [
            (TextStyle::Heading, FontId::new(24.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(13.5, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
        ]
        .into(),
        ..Default::default()
    };

    style.spacing.item_spacing = Vec2::new(10.0, 8.0);
    style.spacing.button_padding = Vec2::new(14.0, 7.0);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.scroll.bar_inner_margin = 4.0;
    style.spacing.scroll.bar_outer_margin = 2.0;
    style.spacing.scroll.floating = true;
    style.interaction.selectable_labels = false;

    ctx.set_style(style);
    // Disable egui's unpersisted built-in keyboard zoom so Resona's persistent
    // AppSettings.ui_scale stays the single source of truth.
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
}

/// Applies the active `AlbumPalette` to `egui::Context` visuals cleanly.
pub fn apply_palette_visuals(ctx: &egui::Context, p: &AlbumPalette) {
    ctx.set_visuals(studio_visuals(p));
}

pub fn studio_visuals(p: &AlbumPalette) -> Visuals {
    let mut v = Visuals::dark();
    v.override_text_color = Some(TEXT_PRIMARY);
    v.panel_fill = p.bg_canvas;
    v.window_fill = p.bg_surface;
    v.extreme_bg_color = blend_rgb(Color32::from_rgb(0x04, 0x05, 0x07), p.bg_canvas, 0.55);
    v.faint_bg_color = p.bg_sidebar;
    v.code_bg_color = p.bg_sidebar;
    v.hyperlink_color = p.primary_hover;
    v.warn_fg_color = WARNING;
    v.error_fg_color = DANGER;

    v.window_corner_radius = CornerRadius::same(PANEL_RADIUS);
    v.window_stroke = Stroke::new(1.0_f32, p.border_subtle);
    v.menu_corner_radius = CornerRadius::same(9);

    v.selection.bg_fill = p.primary_soft;
    v.selection.stroke = Stroke::new(1.0_f32, p.primary);

    v.widgets.noninteractive.bg_fill = p.bg_surface;
    v.widgets.noninteractive.weak_bg_fill = p.bg_sidebar;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border_subtle);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    v.widgets.inactive.bg_fill = p.bg_surface;
    v.widgets.inactive.weak_bg_fill = p.bg_surface;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border_subtle);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.inactive.corner_radius = CornerRadius::same(8);

    v.widgets.hovered.bg_fill = p.bg_hover;
    v.widgets.hovered.weak_bg_fill = p.bg_hover;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border_strong);
    v.widgets.hovered.fg_stroke = Stroke::new(1.2_f32, TEXT_PRIMARY);
    v.widgets.hovered.corner_radius = CornerRadius::same(8);
    v.widgets.hovered.expansion = 0.0;

    v.widgets.active.bg_fill = p.primary_soft;
    v.widgets.active.weak_bg_fill = p.primary_soft;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.primary);
    v.widgets.active.fg_stroke = Stroke::new(1.5_f32, TEXT_PRIMARY);
    v.widgets.active.corner_radius = CornerRadius::same(8);
    v.widgets.active.expansion = 0.0;

    v.widgets.open.bg_fill = p.bg_hover;
    v.widgets.open.weak_bg_fill = p.bg_hover;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, p.border_strong);
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.open.corner_radius = CornerRadius::same(8);

    v
}

// ============================================================================
// GPU-Cheap Ambient Atmospheric Gradients & Glow Washes (Single Mesh Draw Call)
// ============================================================================

/// Paints a smooth vertical linear gradient rectangle in 1 draw call (2 triangles).
pub fn paint_vertical_gradient(painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let mut mesh = Mesh::default();
    mesh.vertices.push(Vertex {
        pos: rect.left_top(),
        uv: WHITE_UV,
        color: top,
    });
    mesh.vertices.push(Vertex {
        pos: rect.right_top(),
        uv: WHITE_UV,
        color: top,
    });
    mesh.vertices.push(Vertex {
        pos: rect.right_bottom(),
        uv: WHITE_UV,
        color: bottom,
    });
    mesh.vertices.push(Vertex {
        pos: rect.left_bottom(),
        uv: WHITE_UV,
        color: bottom,
    });
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(Shape::mesh(mesh));
}

/// Paints a soft elliptical radial glow smoothly fading from `inner` at `center` to `outer` at perimeter.
pub fn paint_radial_glow(
    painter: &Painter,
    clip_rect: Rect,
    center: Pos2,
    rx: f32,
    ry: f32,
    inner: Color32,
    outer: Color32,
) {
    if rx <= 1.0 || ry <= 1.0 {
        return;
    }
    const SEGMENTS: usize = 28;
    let mut mesh = Mesh::default();
    mesh.vertices.push(Vertex {
        pos: center,
        uv: WHITE_UV,
        color: inner,
    });
    for i in 0..SEGMENTS {
        let a = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
        mesh.vertices.push(Vertex {
            pos: pos2(center.x + a.cos() * rx, center.y + a.sin() * ry),
            uv: WHITE_UV,
            color: outer,
        });
    }
    for i in 0..SEGMENTS {
        let next = if i + 1 == SEGMENTS { 1 } else { i as u32 + 2 };
        mesh.indices.extend_from_slice(&[0, i as u32 + 1, next]);
    }
    painter
        .with_clip_rect(clip_rect.intersect(painter.clip_rect()))
        .add(Shape::mesh(mesh));
}

/// Paints a smooth rounded-rectangle multi-stop gradient mesh (zero corner bleed, 1 draw call).
pub fn paint_rounded_gradient_rect(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    top_left: Color32,
    top_right: Color32,
    bottom: Color32,
    stroke: Stroke,
) {
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    let r = radius
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5)
        .max(0.0);
    let sample_color = |p: Pos2| -> Color32 {
        let u = ((p.x - rect.min.x) / rect.width().max(1.0)).clamp(0.0, 1.0);
        let v = ((p.y - rect.min.y) / rect.height().max(1.0)).clamp(0.0, 1.0);
        let top = lerp_rgba(top_left, top_right, u);
        lerp_rgba(top, bottom, v)
    };

    let center = rect.center();
    let mut mesh = Mesh::default();
    mesh.vertices.push(Vertex {
        pos: center,
        uv: WHITE_UV,
        color: sample_color(center),
    });

    const STEPS: usize = 5;
    let corners = [
        (pos2(rect.max.x - r, rect.min.y + r), -FRAC_PI_2, 0.0),
        (pos2(rect.max.x - r, rect.max.y - r), 0.0, FRAC_PI_2),
        (pos2(rect.min.x + r, rect.max.y - r), FRAC_PI_2, PI),
        (pos2(rect.min.x + r, rect.min.y + r), PI, PI + FRAC_PI_2),
    ];

    let mut count = 0u32;
    for (cc, a0, a1) in corners {
        for i in 0..=STEPS {
            let t = i as f32 / STEPS as f32;
            let a = a0 + (a1 - a0) * t;
            let p = pos2(cc.x + a.cos() * r, cc.y + a.sin() * r);
            mesh.vertices.push(Vertex {
                pos: p,
                uv: WHITE_UV,
                color: sample_color(p),
            });
            count += 1;
        }
    }

    for i in 0..count {
        let cur = i + 1;
        let next = if i + 1 == count { 1 } else { i + 2 };
        mesh.indices.extend_from_slice(&[0, cur, next]);
    }

    painter.add(Shape::mesh(mesh));
    if stroke.width > 0.0 {
        painter.rect_stroke(
            rect,
            CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8),
            stroke,
            StrokeKind::Inside,
        );
    }
}

/// Paints a tasteful atmospheric radial/vertical wash along the top of the main content canvas.
pub fn paint_canvas_ambient_wash(painter: &Painter, canvas_rect: Rect, palette: &AlbumPalette) {
    let wash_h = (canvas_rect.height() * 0.48).clamp(220.0, 380.0);
    let wash_rect = Rect::from_min_size(canvas_rect.min, Vec2::new(canvas_rect.width(), wash_h));

    // Keep Pitch Black / Monochrome styles genuinely deep & restrained rather than hazy gray.
    let (_, sat, _) = rgb_to_hsl(palette.primary.r(), palette.primary.g(), palette.primary.b());
    let is_pitch_black =
        palette.bg_canvas.r() <= 6 && palette.bg_canvas.g() <= 6 && palette.bg_canvas.b() <= 10;
    let (top_a, left_a, right_a) = if is_pitch_black {
        (8u8, 14u8, 9u8)
    } else if sat < 0.14 {
        (16u8, 22u8, 14u8)
    } else {
        (30u8, 44u8, 26u8)
    };

    // Gentle top-down tint veil
    paint_vertical_gradient(
        painter,
        wash_rect,
        palette.primary_alpha(top_a),
        Color32::TRANSPARENT,
    );

    // Warm primary spotlight from upper-left
    paint_radial_glow(
        painter,
        canvas_rect,
        pos2(
            canvas_rect.min.x + canvas_rect.width() * 0.22,
            canvas_rect.min.y + 36.0,
        ),
        canvas_rect.width() * 0.46,
        wash_h * 0.92,
        palette.primary_alpha(left_a),
        Color32::TRANSPARENT,
    );

    // Subtle secondary analogous halo toward upper-right
    paint_radial_glow(
        painter,
        canvas_rect,
        pos2(
            canvas_rect.min.x + canvas_rect.width() * 0.78,
            canvas_rect.min.y + 24.0,
        ),
        canvas_rect.width() * 0.36,
        wash_h * 0.78,
        palette.secondary_alpha(right_a),
        Color32::TRANSPARENT,
    );
}

/// Paints a lush dynamic hero card surface infused with `palette.primary` and `palette.secondary`.
pub fn paint_hero_card_backdrop(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    palette: &AlbumPalette,
) {
    let top_left = blend_rgb(palette.bg_surface, palette.primary, 0.30);
    let top_right = blend_rgb(palette.bg_surface, palette.secondary, 0.16);
    let bottom = blend_rgb(palette.bg_canvas, palette.bg_surface, 0.65);
    let border = blend_rgb(palette.border_subtle, palette.primary, 0.34);

    paint_rounded_gradient_rect(
        painter,
        rect,
        radius,
        top_left,
        top_right,
        bottom,
        Stroke::new(1.0_f32, border),
    );
}

// ============================================================================
// System Unicode Font Fallback Loader
// ============================================================================

/// Checks whether an SFNT font binary (TTF/OTF/TTC face 0) contains a `CFF2`
/// table, which `ab_glyph` (used by `epaint`) does not support and would panic on.
pub fn sfnt_is_ab_glyph_compatible(bytes: &[u8]) -> bool {
    if bytes.len() < 12 {
        return false;
    }

    let face_offset: usize = match &bytes[0..4] {
        // Standard TrueType / OpenType single face
        [0x00, 0x01, 0x00, 0x00] | b"true" | b"OTTO" => 0,
        // TrueType Collection (TTC) -> locate offset of face 0
        b"ttcf" => {
            if bytes.len() < 16 {
                return false;
            }
            let num_fonts = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
            if num_fonts == 0 {
                return false;
            }
            u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize
        }
        _ => return false,
    };

    if face_offset.saturating_add(12) > bytes.len() {
        return false;
    }

    let sfnt_tag = &bytes[face_offset..face_offset + 4];
    if !matches!(sfnt_tag, [0x00, 0x01, 0x00, 0x00] | b"true" | b"OTTO") {
        return false;
    }

    let num_tables =
        u16::from_be_bytes([bytes[face_offset + 4], bytes[face_offset + 5]]) as usize;
    let table_dir_start = face_offset + 12;
    let table_dir_end = table_dir_start.saturating_add(num_tables.saturating_mul(16));
    if table_dir_end > bytes.len() {
        return false;
    }

    let mut has_glyph_outline = false;
    for i in 0..num_tables {
        let entry = table_dir_start + i * 16;
        let tag = &bytes[entry..entry + 4];
        if tag == b"CFF2" {
            return false;
        }
        if tag == b"glyf" || tag == b"CFF " {
            has_glyph_outline = true;
        }
    }

    has_glyph_outline
}

fn candidate_system_fonts() -> Vec<(&'static str, &'static str)> {
    #[cfg(target_os = "windows")]
    {
        vec![
            ("sys_segoe_ui", r"C:\Windows\Fonts\segoeui.ttf"),
            ("sys_arial", r"C:\Windows\Fonts\arial.ttf"),
            ("sys_malgun", r"C:\Windows\Fonts\malgun.ttf"),
            ("sys_meiryo", r"C:\Windows\Fonts\meiryo.ttc"),
            ("sys_msyh", r"C:\Windows\Fonts\msyh.ttc"),
            ("sys_msgothic", r"C:\Windows\Fonts\msgothic.ttc"),
            ("sys_seguisym", r"C:\Windows\Fonts\seguisym.ttf"),
        ]
    }
    #[cfg(not(target_os = "windows"))]
    {
        vec![
            (
                "sys_adwaita_sans",
                "/usr/share/fonts/adwaita-sans-fonts/AdwaitaSans-Regular.ttf",
            ),
            (
                "sys_noto_sans_vf",
                "/usr/share/fonts/google-noto-vf/NotoSans[wght].ttf",
            ),
            (
                "sys_noto_sans_deb",
                "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            ),
            (
                "sys_noto_sans_arch",
                "/usr/share/fonts/noto/NotoSans-Regular.ttf",
            ),
            (
                "sys_dejavu_deb",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ),
            (
                "sys_dejavu_fed",
                "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
            ),
            (
                "sys_droid_japanese",
                "/usr/share/fonts/google-droid-sans-fonts/DroidSansJapanese.ttf",
            ),
            (
                "sys_droid_fallback_full",
                "/usr/share/fonts/google-droid-sans-fonts/DroidSansFallbackFull.ttf",
            ),
            (
                "sys_noto_cjk_ot",
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            ),
            (
                "sys_noto_cjk_arch",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            ),
            (
                "sys_noto_cjk_fed",
                "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
            ),
            (
                "sys_noto_cjk_vf",
                "/usr/share/fonts/google-noto-sans-cjk-vf-fonts/NotoSansCJK-VF.ttc",
            ),
            (
                "sys_wqy_microhei",
                "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            ),
            (
                "sys_noto_symbols",
                "/usr/share/fonts/google-noto-vf/NotoSansSymbols[wght].ttf",
            ),
            (
                "sys_noto_arabic",
                "/usr/share/fonts/google-noto-vf/NotoSansArabic[wght].ttf",
            ),
            (
                "sys_noto_devanagari",
                "/usr/share/fonts/google-noto-vf/NotoSansDevanagari[wght].ttf",
            ),
        ]
    }
}

fn install_system_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut loaded_primary = false;
    let mut loaded_count = 0usize;

    for (key, path_str) in candidate_system_fonts() {
        let path = Path::new(path_str);
        if !path.is_file() {
            continue;
        }
        let Ok(meta) = std::fs::metadata(path) else {
            continue;
        };
        if meta.len() > 32 * 1024 * 1024 {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        if !sfnt_is_ab_glyph_compatible(&bytes) {
            tracing::debug!("skipping incompatible SFNT/CFF2 font: {path_str}");
            continue;
        }

        fonts
            .font_data
            .insert(key.to_owned(), Arc::new(FontData::from_owned(bytes)));

        if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
            if !loaded_primary
                && matches!(
                    key,
                    "sys_adwaita_sans"
                        | "sys_segoe_ui"
                        | "sys_noto_sans_vf"
                        | "sys_noto_sans_deb"
                        | "sys_noto_sans_arch"
                )
            {
                prop.insert(0, key.to_owned());
                loaded_primary = true;
            } else {
                prop.push(key.to_owned());
            }
        }
        if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
            mono.push(key.to_owned());
        }
        loaded_count += 1;
        tracing::debug!("loaded Unicode fallback font: {path_str}");
    }

    tracing::info!("configured egui fonts ({loaded_count} system fallback fonts loaded)");
    ctx.set_fonts(fonts);
}

// ============================================================================
// Reusable Palette-Aware Styled Components
// ============================================================================

/// Primary dynamic-accent pill button with WCAG-checked foreground contrast and smooth hover ring.
pub fn accent_pill_button(ui: &mut Ui, palette: &AlbumPalette, label: &str) -> Response {
    let btn = egui::Button::new(
        RichText::new(label)
            .color(palette.on_primary)
            .strong()
            .size(13.5),
    )
    .fill(palette.primary)
    .stroke(Stroke::new(1.0_f32, palette.primary_hover))
    .corner_radius(CornerRadius::same(PILL_RADIUS))
    .min_size(Vec2::new(0.0, 34.0));
    let resp = ui.add(btn).on_hover_cursor(CursorIcon::PointingHand);
    let hover_t = crate::anim::hover_t(
        ui.ctx(),
        resp.id.with("accent_pill_h"),
        resp.hovered() && ui.is_enabled(),
    );
    if hover_t > 0.01 {
        ui.painter().rect_stroke(
            resp.rect.expand(1.5),
            CornerRadius::same(PILL_RADIUS + 1),
            Stroke::new(1.5_f32, palette.primary_alpha((hover_t * 115.0).round() as u8)),
            StrokeKind::Outside,
        );
    }
    resp
}

/// Secondary obsidian pill button (optionally highlighted as active with dynamic accent).
pub fn pill_button(ui: &mut Ui, palette: &AlbumPalette, label: &str, active: bool) -> Response {
    let id = ui.make_persistent_id(("pill_btn", label));
    let active_t = crate::anim::active_t(ui.ctx(), id.with("act"), active);
    let fill = blend_rgb(palette.bg_surface, palette.primary_soft, active_t);
    let border = blend_rgb(palette.border_subtle, palette.primary, active_t);
    let text_color = blend_rgb(TEXT_SECONDARY, TEXT_PRIMARY, active_t);
    let btn = egui::Button::new(RichText::new(label).color(text_color).size(13.0))
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(PILL_RADIUS))
        .min_size(Vec2::new(0.0, 30.0));
    ui.add(btn).on_hover_cursor(CursorIcon::PointingHand)
}

/// Small metadata pill badge adapted to the active album palette.
pub fn badge(ui: &mut Ui, palette: &AlbumPalette, text: &str, accent: bool) {
    let (fill, stroke, color) = if accent {
        (
            palette.primary_soft,
            Stroke::new(1.0_f32, palette.primary),
            palette.primary_hover,
        )
    } else {
        (
            palette.bg_hover,
            Stroke::new(1.0_f32, palette.border_subtle),
            TEXT_SECONDARY,
        )
    };
    Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(color).strong());
        });
}

/// Clean section heading with optional muted trailing caption.
pub fn section_header(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .size(18.5)
                .strong()
                .color(TEXT_PRIMARY),
        );
        if let Some(sub) = subtitle {
            ui.add_space(6.0);
            ui.label(RichText::new(sub).size(12.5).color(TEXT_MUTED));
        }
    });
}

/// Embedded 64×64 Resona PNG brand icon for window chrome and sidebar header.
pub const RESONA_ICON_PNG: &[u8] = include_bytes!("../../../assets/icons/resona-64.png");

/// Loads the embedded Resona 64×64 PNG icon for native window chrome (with procedural fallback).
pub fn load_app_icon() -> IconData {
    if let Ok(img) = image::load_from_memory(RESONA_ICON_PNG) {
        let rgba = img.to_rgba8();
        let (width, height) = rgba.dimensions();
        if width > 0 && height > 0 {
            return IconData {
                rgba: rgba.into_raw(),
                width,
                height,
            };
        }
    }
    generate_app_icon()
}

/// Decodes the embedded Resona 64×64 PNG icon into an `egui::ColorImage` for UI rendering.
pub fn load_brand_icon_color_image() -> Option<egui::ColorImage> {
    let img = image::load_from_memory(RESONA_ICON_PNG).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        rgba.as_raw(),
    ))
}

/// Programmatically generates a crisp 32x32 crimson-coral rounded-square app icon
/// with a centered white play triangle as a fallback for native window chrome.
pub fn generate_app_icon() -> IconData {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    let cx = 15.5f32;
    let cy = 15.5f32;

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32;
            let fy = y as f32;

            let qx = (fx - cx).abs() - 8.5;
            let qy = (fy - cy).abs() - 8.5;
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - 7.0;
            let alpha = (0.5 - dist).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }

            let t = fy / (size as f32 - 1.0);
            let mut r = 255.0 * (1.0 - t) + 217.0 * t;
            let mut g = 77.0 * (1.0 - t) + 38.0 * t;
            let mut b = 109.0 * (1.0 - t) + 73.0 * t;

            let px = fx - 12.2;
            let py = fy - 15.5;
            let in_tri = (0.0..=10.5).contains(&px) && py.abs() <= (10.5 - px) * 0.62;
            if in_tri {
                r = 255.0;
                g = 255.0;
                b = 255.0;
            }

            let idx = (y * size + x) * 4;
            rgba[idx] = r as u8;
            rgba[idx + 1] = g as u8;
            rgba[idx + 2] = b as u8;
            rgba[idx + 3] = (alpha * 255.0) as u8;
        }
    }

    IconData {
        rgba,
        width: size as u32,
        height: size as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_cff2_variable_fonts() {
        let mut fake_cff2 = Vec::new();
        fake_cff2.extend_from_slice(b"OTTO");
        fake_cff2.extend_from_slice(&1u16.to_be_bytes());
        fake_cff2.extend_from_slice(&[0u8; 6]);
        fake_cff2.extend_from_slice(b"CFF2");
        fake_cff2.extend_from_slice(&[0u8; 12]);
        assert!(!sfnt_is_ab_glyph_compatible(&fake_cff2));
    }

    #[test]
    fn accepts_standard_truetype_glyf_font() {
        let mut fake_ttf = Vec::new();
        fake_ttf.extend_from_slice(&[0x00, 0x01, 0x00, 0x00]);
        fake_ttf.extend_from_slice(&1u16.to_be_bytes());
        fake_ttf.extend_from_slice(&[0u8; 6]);
        fake_ttf.extend_from_slice(b"glyf");
        fake_ttf.extend_from_slice(&[0u8; 12]);
        assert!(sfnt_is_ab_glyph_compatible(&fake_ttf));
    }

    #[test]
    fn generates_valid_app_icon_dimensions() {
        let icon = generate_app_icon();
        assert_eq!(icon.width, 32);
        assert_eq!(icon.height, 32);
        assert_eq!(icon.rgba.len(), 32 * 32 * 4);

        let embedded = load_app_icon();
        assert_eq!(embedded.width, 64);
        assert_eq!(embedded.height, 64);
        assert_eq!(embedded.rgba.len(), 64 * 64 * 4);

        let color_img = load_brand_icon_color_image().expect("decode embedded resona-64.png");
        assert_eq!(color_img.size, [64, 64]);
    }

    #[test]
    fn rgb_hsl_roundtrip_is_accurate() {
        let samples = [
            Color32::from_rgb(0xFF, 0x3B, 0x5C),
            Color32::from_rgb(0x4C, 0x7E, 0xFF),
            Color32::from_rgb(0x1F, 0xD6, 0x9A),
            Color32::from_rgb(0xF2, 0xA9, 0x3B),
            Color32::from_rgb(0xC0, 0x4C, 0xE8),
        ];
        for c in samples {
            let (h, s, l) = rgb_to_hsl(c.r(), c.g(), c.b());
            let back = hsl_to_rgb(h, s, l);
            assert!((c.r() as i16 - back.r() as i16).abs() <= 2);
            assert!((c.g() as i16 - back.g() as i16).abs() <= 2);
            assert!((c.b() as i16 - back.b() as i16).abs() <= 2);
        }
    }

    #[test]
    fn wcag_contrast_picks_dark_ink_on_bright_accents_and_white_on_deep_accents() {
        // Bright amber / emerald -> dark obsidian ink
        assert_eq!(
            contrast_foreground(Color32::from_rgb(0xF5, 0xB8, 0x41)),
            INK_DARK
        );
        assert_eq!(
            contrast_foreground(Color32::from_rgb(0x22, 0xD8, 0x9C)),
            INK_DARK
        );
        // Deep indigo / crimson -> crisp white
        assert_eq!(
            contrast_foreground(Color32::from_rgb(0x4B, 0x6B, 0xFF)),
            Color32::WHITE
        );
        assert_eq!(contrast_foreground(ACCENT), Color32::WHITE);
    }

    #[test]
    fn palette_infuses_obsidian_surfaces_subtly() {
        let cobalt = Color32::from_rgb(0x4B, 0x76, 0xFF);
        let pal = AlbumPalette::from_primary(cobalt, Color32::from_rgb(0x88, 0x62, 0xFF));
        // Canvas stays dark (blue channel boosted noticeably over neutral #12, never blinding)
        assert!(pal.bg_canvas.b() > BG_CANVAS.b() + 15);
        assert!(pal.bg_canvas.r() < 55 && pal.bg_canvas.g() < 55 && pal.bg_canvas.b() < 65);
        // Lerp endpoints match cleanly
        assert_eq!(
            AlbumPalette::lerp(AlbumPalette::default_studio(), pal, 0.0).primary,
            ACCENT
        );
        assert_eq!(
            AlbumPalette::lerp(AlbumPalette::default_studio(), pal, 1.0).primary,
            cobalt
        );
    }

    #[test]
    fn dynamic_theme_instant_snap_does_not_transition() {
        let mut dt = DynamicTheme::default();
        assert!(!dt.is_transitioning());
        let pal = AlbumPalette::from_primary(
            Color32::from_rgb(0x1F, 0xD6, 0x9A),
            Color32::from_rgb(0x28, 0xB8, 0xE6),
        );
        dt.set_target(Some("demo://emerald"), pal, true);
        assert!(!dt.is_transitioning());
        assert_eq!(dt.current.primary, pal.primary);

        // Animated target starts transition; setting identical target preserves settled state
        let mut dt2 = DynamicTheme::default();
        dt2.set_target(Some("demo://emerald"), pal, false);
        assert!(dt2.is_transitioning());
    }

    #[test]
    fn theme_style_presets_and_settings_roundtrip() {
        assert!(ThemeStyle::AutoAlbum.preset_palette().is_none());
        let amoled = ThemeStyle::PitchBlack
            .preset_palette()
            .expect("pitch black preset");
        assert_eq!(amoled.bg_canvas, Color32::from_rgb(0x00, 0x00, 0x00));
        assert_eq!(amoled.bg_sidebar, Color32::from_rgb(0x08, 0x08, 0x0A));

        let mono = ThemeStyle::Monochrome
            .preset_palette()
            .expect("monochrome preset");
        assert_eq!(mono.primary, Color32::from_rgb(0xD4, 0xD8, 0xE4));

        for &style in ThemeStyle::ALL {
            assert!(!style.display_name().is_empty());
            assert!(!style.short_label().is_empty());
        }

        let tmp = std::env::temp_dir().join("resona_settings_test.json");
        let saved = AppSettings {
            theme_style: ThemeStyle::PitchBlack,
            ui_scale: 1.25,
            close_to_tray: false,
            animations_enabled: false,
            auto_check_updates: false,
            launch_at_login: true,
            autoplay_radio: false,
            remember_volume: false,
            saved_volume: 0.42,
            saved_muted: true,
            audio_quality: ytm_core::AudioQuality::Normal,
        };
        save_settings_to_path(&tmp, &saved).expect("save settings");
        let loaded = load_settings_from_path(&tmp);
        assert_eq!(loaded, saved);
        let _ = std::fs::remove_file(&tmp);

        // Legacy v0.2.1 settings.json without `close_to_tray`, `animations_enabled`, or `ui_scale`
        // preserves defaults cleanly.
        let legacy: AppSettings =
            serde_json::from_str(r#"{"theme_style":"ObsidianCrimson"}"#).expect("legacy json");
        assert_eq!(legacy.theme_style, ThemeStyle::ObsidianCrimson);
        assert!((legacy.ui_scale - UI_SCALE_DEFAULT).abs() < 1e-6);
        assert!(legacy.close_to_tray);
        assert!(legacy.animations_enabled);
        assert!((AppSettings::default().ui_scale - UI_SCALE_DEFAULT).abs() < 1e-6);
        assert!(AppSettings::default().close_to_tray);
        assert!(AppSettings::default().animations_enabled);
    }

    #[test]
    fn v021_settings_json_deserializes_with_expected_defaults() {
        let legacy_json = r#"{ "theme_style": "PitchBlack" }"#;
        let parsed: AppSettings =
            serde_json::from_str(legacy_json).expect("v0.2.1 settings.json must deserialize");
        assert_eq!(parsed.theme_style, ThemeStyle::PitchBlack);
        assert!((parsed.ui_scale - 1.0).abs() < 1e-6);
        assert!(parsed.close_to_tray);
        assert!(parsed.animations_enabled);
        assert!(parsed.auto_check_updates);
        assert!(!parsed.launch_at_login);
        assert!(parsed.autoplay_radio);
        assert!(parsed.remember_volume);
        assert!((parsed.saved_volume - 0.85).abs() < 1e-6);
        assert!(!parsed.saved_muted);
        assert_eq!(parsed.audio_quality, ytm_core::AudioQuality::Auto);

        let empty_parsed: AppSettings =
            serde_json::from_str("{}").expect("empty object must deserialize to defaults");
        assert_eq!(empty_parsed, AppSettings::default());

        let mut bad_vol = AppSettings {
            saved_volume: f32::NAN,
            ..Default::default()
        };
        assert!((bad_vol.sanitized_volume() - 0.85).abs() < 1e-6);
        bad_vol.saved_volume = 1.8;
        assert!((bad_vol.sanitized_volume() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn ui_scale_clamping_nan_stepping_and_v030_compat() {
        // v0.3.0 settings.json without `ui_scale` deserializes cleanly with default 1.0
        let v030_json = r#"{
            "theme_style": "MidnightBlue",
            "close_to_tray": true,
            "animations_enabled": false,
            "auto_check_updates": true,
            "launch_at_login": false,
            "autoplay_radio": true,
            "remember_volume": true,
            "saved_volume": 0.72,
            "saved_muted": false,
            "audio_quality": "High"
        }"#;
        let parsed: AppSettings =
            serde_json::from_str(v030_json).expect("v0.3.0 settings.json must deserialize");
        assert_eq!(parsed.theme_style, ThemeStyle::MidnightBlue);
        assert!((parsed.ui_scale - 1.0).abs() < 1e-6);
        assert!((parsed.sanitized_ui_scale() - 1.0).abs() < 1e-6);

        // Out-of-range and non-finite clamping
        assert!((clamp_ui_scale(f32::NAN) - 1.0).abs() < 1e-6);
        assert!((clamp_ui_scale(f32::INFINITY) - 1.0).abs() < 1e-6);
        assert!((clamp_ui_scale(f32::NEG_INFINITY) - 1.0).abs() < 1e-6);
        assert!((clamp_ui_scale(-1.0) - UI_SCALE_MIN).abs() < 1e-6);
        assert!((clamp_ui_scale(0.50) - UI_SCALE_MIN).abs() < 1e-6);
        assert!((clamp_ui_scale(0.85) - 0.85).abs() < 1e-6);
        assert!((clamp_ui_scale(1.0) - 1.0).abs() < 1e-6);
        assert!((clamp_ui_scale(1.25) - 1.25).abs() < 1e-6);
        assert!((clamp_ui_scale(1.50) - 1.50).abs() < 1e-6);
        assert!((clamp_ui_scale(3.00) - UI_SCALE_MAX).abs() < 1e-6);

        // Loading out-of-range JSON from disk clamps ui_scale automatically
        let tmp_high = std::env::temp_dir().join("resona_ui_scale_high_test.json");
        std::fs::write(&tmp_high, r#"{"ui_scale": 4.25}"#).expect("write high scale");
        let loaded_high = load_settings_from_path(&tmp_high);
        assert!((loaded_high.ui_scale - UI_SCALE_MAX).abs() < 1e-6);
        let _ = std::fs::remove_file(&tmp_high);

        let tmp_low = std::env::temp_dir().join("resona_ui_scale_low_test.json");
        std::fs::write(&tmp_low, r#"{"ui_scale": 0.20}"#).expect("write low scale");
        let loaded_low = load_settings_from_path(&tmp_low);
        assert!((loaded_low.ui_scale - UI_SCALE_MIN).abs() < 1e-6);
        let _ = std::fs::remove_file(&tmp_low);

        // Keyboard zoom stepping up across all presets
        let mut s = 0.90;
        let expected_up = [1.00, 1.15, 1.25, 1.40, 1.50, 1.50];
        for exp in expected_up {
            s = step_ui_scale(s, 1);
            assert!((s - exp).abs() < 1e-6, "expected {exp}, got {s}");
        }

        // Keyboard zoom stepping down across all presets
        let expected_down = [1.40, 1.25, 1.15, 1.00, 0.90, 0.90];
        for exp in expected_down {
            s = step_ui_scale(s, -1);
            assert!((s - exp).abs() < 1e-6, "expected {exp}, got {s}");
        }

        // Intermediate / custom / NaN values
        assert!((step_ui_scale(1.20, 1) - 1.25).abs() < 1e-6);
        assert!((step_ui_scale(1.20, -1) - 1.15).abs() < 1e-6);
        assert!((step_ui_scale(0.85, 1) - 0.90).abs() < 1e-6);
        assert!((step_ui_scale(0.85, -1) - 0.85).abs() < 1e-6);
        assert!((step_ui_scale(f32::NAN, 1) - 1.15).abs() < 1e-6);
        assert!((step_ui_scale(1.25, 0) - 1.25).abs() < 1e-6);

        assert_eq!(format_ui_scale_percent(1.0), "100%");
        assert_eq!(format_ui_scale_percent(1.25), "125%");
        assert_eq!(format_ui_scale_percent(f32::NAN), "100%");
    }
}

use std::path::Path;
use std::sync::Arc;

use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, IconData, Margin,
    Response, RichText, Stroke, Style, TextStyle, Ui, Vec2, Visuals,
};

// ============================================================================
// Obsidian Studio Dark Palette
// ============================================================================

/// Deep obsidian main canvas (`#0D0E12`).
pub const BG_CANVAS: Color32 = Color32::from_rgb(0x0D, 0x0E, 0x12);
/// Sidebar & bottom player bar chrome (`#13151B`).
pub const BG_CHROME: Color32 = Color32::from_rgb(0x13, 0x15, 0x1B);
/// Cards, inputs, modals (`#1A1D25`).
pub const BG_SURFACE: Color32 = Color32::from_rgb(0x1A, 0x1D, 0x25);
/// Elevated / hovered cards (`#20242F`).
pub const BG_ELEVATED: Color32 = Color32::from_rgb(0x20, 0x24, 0x2F);
/// Subtle hairlines & hover fills (`#242834`).
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(0x24, 0x28, 0x34);
/// Emphasized borders (`#32384A`).
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x32, 0x38, 0x4A);

/// Crisp YouTube Music crimson-coral accent (`#FF3B5C`).
pub const ACCENT: Color32 = Color32::from_rgb(0xFF, 0x3B, 0x5C);
/// Bright hover accent (`#FF5773`).
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0xFF, 0x57, 0x73);
/// Soft translucent crimson pill fill.
pub const ACCENT_SOFT: Color32 = Color32::from_rgba_premultiplied(0x3B, 0x16, 0x20, 0xFF);

/// Primary crisp ink (`#F4F5F7`).
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xF4, 0xF5, 0xF7);
/// Secondary legible ink (`#9BA3B4`).
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0x9B, 0xA3, 0xB4);
/// Muted metadata ink (`#646D80`).
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x64, 0x6D, 0x80);

/// Semantic status colors.
pub const WARNING: Color32 = Color32::from_rgb(0xFB, 0xBF, 0x24);
pub const DANGER: Color32 = Color32::from_rgb(0xF8, 0x71, 0x71);

// ============================================================================
// Layout Metrics
// ============================================================================

pub const SIDEBAR_WIDTH: f32 = 220.0;
pub const PLAYER_BAR_HEIGHT: f32 = 84.0;
pub const CARD_RADIUS: u8 = 10;
pub const PILL_RADIUS: u8 = 18;
pub const PANEL_RADIUS: u8 = 12;

/// Configure egui visuals, typography, spacing, and Unicode fallback fonts.
pub fn configure_context(ctx: &egui::Context) {
    install_system_fonts(ctx);

    let mut style = Style {
        visuals: studio_visuals(),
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
}

fn studio_visuals() -> Visuals {
    let mut v = Visuals::dark();
    v.override_text_color = Some(TEXT_PRIMARY);
    v.panel_fill = BG_CANVAS;
    v.window_fill = BG_SURFACE;
    v.extreme_bg_color = Color32::from_rgb(0x0A, 0x0B, 0x0E);
    v.faint_bg_color = BG_CHROME;
    v.code_bg_color = BG_CHROME;
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARNING;
    v.error_fg_color = DANGER;

    v.window_corner_radius = CornerRadius::same(PANEL_RADIUS);
    v.window_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    v.menu_corner_radius = CornerRadius::same(8);

    v.selection.bg_fill = ACCENT_SOFT;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);

    v.widgets.noninteractive.bg_fill = BG_SURFACE;
    v.widgets.noninteractive.weak_bg_fill = BG_CHROME;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    v.widgets.inactive.bg_fill = BG_SURFACE;
    v.widgets.inactive.weak_bg_fill = BG_SURFACE;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.inactive.corner_radius = CornerRadius::same(8);

    v.widgets.hovered.bg_fill = BG_ELEVATED;
    v.widgets.hovered.weak_bg_fill = BORDER_SUBTLE;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    v.widgets.hovered.fg_stroke = Stroke::new(1.2_f32, TEXT_PRIMARY);
    v.widgets.hovered.corner_radius = CornerRadius::same(8);
    v.widgets.hovered.expansion = 0.0;

    v.widgets.active.bg_fill = BORDER_SUBTLE;
    v.widgets.active.weak_bg_fill = BORDER_SUBTLE;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    v.widgets.active.fg_stroke = Stroke::new(1.5_f32, TEXT_PRIMARY);
    v.widgets.active.corner_radius = CornerRadius::same(8);
    v.widgets.active.expansion = 0.0;

    v.widgets.open.bg_fill = BG_ELEVATED;
    v.widgets.open.weak_bg_fill = BG_ELEVATED;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.open.corner_radius = CornerRadius::same(8);

    v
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
            // ab_glyph / ttf-parser outline extraction rejects CFF2 variable fonts.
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
            // Modern crisp sans-serif UI + pan-European/Cyrillic coverage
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
            // CJK fallbacks (TrueType / non-CFF2 collections)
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
            // Symbols & additional scripts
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
        // Skip absurdly huge font files to keep RAM minimal during gaming.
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
// Reusable Styled Components
// ============================================================================

/// Primary crimson-coral pill button.
pub fn accent_pill_button(ui: &mut Ui, label: &str) -> Response {
    let btn = egui::Button::new(RichText::new(label).color(Color32::WHITE).strong().size(13.5))
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(PILL_RADIUS))
        .min_size(Vec2::new(0.0, 34.0));
    ui.add(btn)
}

/// Secondary obsidian pill button (optionally highlighted as active).
pub fn pill_button(ui: &mut Ui, label: &str, active: bool) -> Response {
    let (fill, stroke, text_color) = if active {
        (ACCENT_SOFT, Stroke::new(1.0_f32, ACCENT), TEXT_PRIMARY)
    } else {
        (BG_SURFACE, Stroke::new(1.0_f32, BORDER_SUBTLE), TEXT_SECONDARY)
    };
    let btn = egui::Button::new(RichText::new(label).color(text_color).size(13.0))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(PILL_RADIUS))
        .min_size(Vec2::new(0.0, 30.0));
    ui.add(btn)
}

/// Small metadata pill badge.
pub fn badge(ui: &mut Ui, text: &str, accent: bool) {
    let (fill, stroke, color) = if accent {
        (ACCENT_SOFT, Stroke::new(1.0_f32, ACCENT), ACCENT_HOVER)
    } else {
        (BG_ELEVATED, Stroke::new(1.0_f32, BORDER_SUBTLE), TEXT_SECONDARY)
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

/// Programmatically generates a crisp 32x32 crimson-coral rounded-square app icon
/// with a centered white play triangle for native window chrome.
pub fn generate_app_icon() -> IconData {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    let cx = 15.5f32;
    let cy = 15.5f32;

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32;
            let fy = y as f32;

            // Signed distance to rounded square (radius 7)
            let qx = (fx - cx).abs() - 8.5;
            let qy = (fy - cy).abs() - 8.5;
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - 7.0;
            let alpha = (0.5 - dist).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }

            // Subtle vertical studio gradient from coral (#FF4D6D) to deep crimson (#D92649)
            let t = fy / (size as f32 - 1.0);
            let mut r = 255.0 * (1.0 - t) + 217.0 * t;
            let mut g = 77.0 * (1.0 - t) + 38.0 * t;
            let mut b = 109.0 * (1.0 - t) + 73.0 * t;

            // White play triangle inside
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
        // Minimal synthetic SFNT header with 1 table named "CFF2"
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
    }
}

use egui::load::SizedTexture;
use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Image, Layout, Margin, Rect,
    Response, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use ytm_core::{AudioQuality, PlaybackStatus};

use crate::anim;
use crate::app::{UiAction, UpdateUiStatus, YtMusicApp};
use crate::icons::{self, Icon};
use crate::install::DesktopIntegrationStatus;
use crate::theme::{self, AlbumPalette, ThemeStyle};
use crate::updater;
use crate::views;

/// GitHub repository URL displayed in About Resona.
pub const REPO_URL: &str = "https://github.com/Grinnazar/yt-music-fast";

/// Real keyboard shortcuts bound in `app::YtMusicApp::handle_keyboard_shortcuts`.
pub const KEYBOARD_SHORTCUTS: &[(&str, &str)] = &[
    ("Play / Pause", "Space"),
    ("Seek ±5 seconds", "Left / Right"),
    ("Previous / Next track", "Ctrl+Left / Right"),
    ("Volume ±5%", "Up / Down"),
    ("Mute / Unmute", "M"),
    ("Search catalog", "Ctrl+F"),
    ("Toggle Karaoke Lyrics", "L"),
    ("Toggle Up Next Queue", "Q"),
    ("Navigate Back / Forward", "Alt+Left / Right"),
    ("Open Settings", "Ctrl+,"),
    ("Zoom UI in / out / reset", "Ctrl++ / Ctrl+- / Ctrl+0"),
    ("Quit Resona", "Ctrl+Q"),
];

/// Full-page Obsidian Studio Settings view with organized preference cards.
pub fn render(app: &mut YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    let palette = app.palette();

    Frame::new()
        .inner_margin(Margin::symmetric(28, 20))
        .show(ui, |ui| {
            // Top bar: Back/Forward + Settings title + version badge
            ui.horizontal(|ui| {
                views::render_nav_history_buttons(app, ui, actions);
                ui.add_space(10.0);

                ui.label(
                    RichText::new("Settings")
                        .size(25.0)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );

                if ui.available_width() >= 310.0 {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Preferences & studio configuration")
                            .size(13.0)
                            .color(theme::TEXT_MUTED),
                    );
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    compact_badge(
                        ui,
                        &palette,
                        &format!("v{}", updater::CURRENT_VERSION),
                        false,
                    );
                });
            });

            ui.add_space(16.0);

            ScrollArea::vertical()
                .id_salt("settings_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let avail_w = ui.available_width();
                    let content_w = (avail_w - 8.0).clamp(320.0, 880.0);
                    let pad_x = ((avail_w - content_w) * 0.5).max(0.0);

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        if pad_x > 0.0 {
                            ui.add_space(pad_x);
                        }
                        ui.vertical(|ui| {
                            ui.set_width(content_w);
                            ui.spacing_mut().item_spacing.y = 16.0;

                            render_appearance_card(app, ui, &palette, actions);
                            render_window_system_card(app, ui, &palette, actions);
                            render_playback_audio_card(app, ui, &palette, actions);
                            render_account_storage_card(app, ui, &palette, actions);
                            render_shortcuts_card(ui, &palette);
                            render_about_card(app, ui, &palette, actions);

                            ui.add_space(8.0);
                        });
                    });
                });
        });
}

// ============================================================================
// Card 1: Appearance
// ============================================================================

fn render_appearance_card(
    app: &YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    let active_theme_desc = theme_style_description(app.settings.theme_style);
    settings_card(
        ui,
        palette,
        "Appearance",
        "Color theme presets, interface scaling, and motion",
        |ui| {
            // Theme preset header + active caption
            let header_w = ui.available_width();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Theme preset")
                        .size(13.5)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );
                if header_w >= 460.0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(active_theme_desc)
                                    .size(11.8)
                                    .color(theme::TEXT_MUTED),
                            )
                            .truncate(),
                        );
                    });
                }
            });
            ui.add_space(8.0);

            render_theme_preset_grid(ui, palette, app.settings.theme_style, actions);

            row_divider(ui, palette);

            render_ui_scale_row(ui, palette, app.settings.sanitized_ui_scale(), actions);

            row_divider(ui, palette);

            let anim_enabled = app.settings.animations_enabled;
            setting_row(
                ui,
                "Interface animations",
                "Subtle playback indicator & UI transitions; pauses when unfocused",
                56.0,
                |ui| {
                    if studio_toggle(ui, palette, "toggle_animations", anim_enabled) {
                        actions.push(UiAction::SetAnimationsEnabled(!anim_enabled));
                    }
                },
            );
        },
    );
}

fn render_ui_scale_row(
    ui: &mut Ui,
    palette: &AlbumPalette,
    current_scale: f32,
    actions: &mut Vec<UiAction>,
) {
    let is_default = (current_scale - theme::UI_SCALE_DEFAULT).abs() < 0.005;
    let pct_label = theme::format_ui_scale_percent(current_scale);
    let avail_w = ui.available_width();
    let control_w = ui_scale_control_width();
    let side_by_side = avail_w >= control_w + 260.0;

    let render_header_and_desc = |ui: &mut Ui, width: f32, actions: &mut Vec<UiAction>| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            ui.label(
                RichText::new("UI scale")
                    .size(13.5)
                    .strong()
                    .color(theme::TEXT_PRIMARY),
            );
            compact_badge(ui, palette, &pct_label, !is_default);
            if !is_default && reset_scale_pill(ui, palette).clicked() {
                actions.push(UiAction::SetUiScale(theme::UI_SCALE_DEFAULT));
            }
        });
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Optional interface zoom for larger or more compact layouts (Ctrl++ / Ctrl+- / Ctrl+0)",
                )
                .size(12.0)
                .color(theme::TEXT_SECONDARY),
            )
            .wrap(),
        );
    };

    if side_by_side {
        let text_w = (avail_w - control_w - 16.0).max(180.0);
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                vec2(text_w, 0.0),
                Layout::top_down(Align::LEFT),
                |ui| {
                    render_header_and_desc(ui, text_w, actions);
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(next_scale) = ui_scale_segmented_control(ui, palette, current_scale) {
                    actions.push(UiAction::SetUiScale(next_scale));
                }
            });
        });
    } else {
        ui.vertical(|ui| {
            render_header_and_desc(ui, avail_w, actions);
            ui.add_space(8.0);
            if let Some(next_scale) = ui_scale_segmented_control(ui, palette, current_scale) {
                actions.push(UiAction::SetUiScale(next_scale));
            }
        });
    }
}

fn ui_scale_control_width() -> f32 {
    let seg_w = 48.0;
    let pad = 3.0;
    let gap = 3.0;
    let count = theme::UI_SCALE_PRESETS.len() as f32;
    pad * 2.0 + seg_w * count + gap * (count - 1.0)
}

/// Compact clickable `Reset` cue displayed next to the UI scale badge when != `100%`.
fn reset_scale_pill(ui: &mut Ui, palette: &AlbumPalette) -> Response {
    let label = "Reset";
    let font_id = FontId::proportional(11.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font_id, theme::TEXT_SECONDARY);
    let size = vec2((galley.size().x + 16.0).max(46.0), 21.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Reset UI scale to 100% (Ctrl+0)");

    if ui.is_rect_visible(rect) {
        let hover_t = anim::hover_t(ui.ctx(), resp.id.with("reset_scale_h"), resp.hovered());
        let fill = theme::blend_rgb(palette.bg_sidebar, palette.bg_hover, hover_t);
        let border = theme::blend_rgb(palette.border_subtle, palette.primary, hover_t);
        let fg = theme::lerp_rgba(theme::TEXT_SECONDARY, theme::TEXT_PRIMARY, hover_t);
        ui.painter().rect(
            rect,
            CornerRadius::same(10),
            fill,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
        let text_pos = pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter()
            .galley_with_override_text_color(text_pos, galley, fg);
    }

    resp
}

/// Obsidian segmented preset selector for `ui_scale` (`90%`..`150%`, click-to-apply).
fn ui_scale_segmented_control(
    ui: &mut Ui,
    palette: &AlbumPalette,
    current: f32,
) -> Option<f32> {
    let mut selected_next = None;
    let seg_w = 48.0;
    let seg_h = 26.0;
    let pad = 3.0;
    let gap = 3.0;
    let total_w = ui_scale_control_width();
    let total_h = pad * 2.0 + seg_h;

    let (rail_rect, _) = ui.allocate_exact_size(vec2(total_w, total_h), Sense::hover());
    if ui.is_rect_visible(rail_rect) {
        ui.painter().rect(
            rail_rect,
            CornerRadius::same(9),
            palette.bg_canvas,
            Stroke::new(1.0_f32, palette.border_subtle),
            StrokeKind::Inside,
        );
    }

    for (idx, &preset) in theme::UI_SCALE_PRESETS.iter().enumerate() {
        let x = rail_rect.min.x + pad + idx as f32 * (seg_w + gap);
        let seg_rect = Rect::from_min_size(pos2(x, rail_rect.min.y + pad), vec2(seg_w, seg_h));
        let pct_label = theme::format_ui_scale_percent(preset);
        let is_default_preset = (preset - theme::UI_SCALE_DEFAULT).abs() < 0.005;
        let tip = if is_default_preset {
            "Set UI scale to 100% (Default)".to_owned()
        } else {
            format!("Set UI scale to {pct_label}")
        };
        let resp = ui
            .interact(seg_rect, ui.id().with(("ui_scale_seg", idx)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(tip);

        let active = (current - preset).abs() < 0.005;
        if ui.is_rect_visible(seg_rect) {
            let hover_t = anim::hover_t(ui.ctx(), resp.id.with("sseg_h"), resp.hovered());
            let active_t = anim::active_t(ui.ctx(), resp.id.with("sseg_a"), active);

            if hover_t > 0.01 && active_t < 0.99 {
                ui.painter().rect_filled(
                    seg_rect,
                    CornerRadius::same(7),
                    theme::with_alpha(
                        palette.bg_hover,
                        (hover_t * (1.0 - active_t) * 255.0).round() as u8,
                    ),
                );
            }
            if active_t > 0.01 {
                ui.painter().rect(
                    seg_rect,
                    CornerRadius::same(7),
                    theme::with_alpha(palette.primary_soft, (active_t * 255.0).round() as u8),
                    Stroke::new(
                        1.0_f32,
                        theme::with_alpha(palette.primary, (active_t * 255.0).round() as u8),
                    ),
                    StrokeKind::Inside,
                );
            }
            let fg = theme::lerp_rgba(
                theme::TEXT_SECONDARY,
                theme::TEXT_PRIMARY,
                active_t.max(hover_t),
            );
            ui.painter().text(
                seg_rect.center(),
                Align2::CENTER_CENTER,
                &pct_label,
                FontId::proportional(11.8),
                fg,
            );
        }

        if resp.clicked() && !active {
            selected_next = Some(preset);
        }
    }

    selected_next
}

fn render_theme_preset_grid(
    ui: &mut Ui,
    palette: &AlbumPalette,
    current: ThemeStyle,
    actions: &mut Vec<UiAction>,
) {
    let avail_w = ui.available_width();
    let cols = if avail_w >= 680.0 {
        5
    } else if avail_w >= 430.0 {
        3
    } else {
        2
    };
    let gap = 9.0;
    let tile_w = ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).max(100.0);
    let tile_h = 54.0;

    let chunks: Vec<&[ThemeStyle]> = ThemeStyle::ALL.chunks(cols).collect();
    for (row_idx, row_styles) in chunks.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &style in *row_styles {
                let selected = current == style;
                let (rect, resp) = ui.allocate_exact_size(vec2(tile_w, tile_h), Sense::click());
                let resp = resp
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(theme_style_description(style));

                if ui.is_rect_visible(rect) {
                    let hover_t = anim::hover_t(ui.ctx(), resp.id.with("preset_h"), resp.hovered());
                    let active_t = anim::active_t(ui.ctx(), resp.id.with("preset_a"), selected);
                    let base_fill = theme::blend_rgb(palette.bg_sidebar, palette.bg_hover, hover_t);
                    let fill = theme::blend_rgb(base_fill, palette.primary_soft, active_t);
                    let base_border =
                        theme::blend_rgb(palette.border_subtle, palette.border_strong, hover_t);
                    let border = theme::blend_rgb(base_border, palette.primary, active_t);
                    let stroke_w: f32 = 1.0 + 0.4 * active_t;

                    ui.painter().rect(
                        rect,
                        CornerRadius::same(9),
                        fill,
                        Stroke::new(stroke_w, border),
                        StrokeKind::Inside,
                    );

                    // Top strip: crisp swatch dot + optional checkmark
                    let swatch_center = pos2(rect.min.x + 18.0, rect.min.y + 18.0);
                    views::sidebar::paint_theme_swatch(
                        ui.painter(),
                        swatch_center,
                        7.5,
                        style,
                        palette,
                    );

                    // Mini accent preview bar beside swatch
                    let (swatch_bg, swatch_accent) = if style == ThemeStyle::AutoAlbum {
                        (palette.bg_canvas, palette.primary)
                    } else {
                        style.swatch_colors()
                    };
                    let bar_rect = Rect::from_min_size(
                        pos2(rect.min.x + 32.0, rect.min.y + 13.0),
                        vec2((tile_w - 60.0).clamp(24.0, 62.0), 10.0),
                    );
                    ui.painter()
                        .rect_filled(bar_rect, CornerRadius::same(4), swatch_bg);
                    let accent_pill = Rect::from_min_size(
                        pos2(bar_rect.min.x + 2.0, bar_rect.min.y + 2.0),
                        vec2(bar_rect.width() * 0.45, 6.0),
                    );
                    ui.painter()
                        .rect_filled(accent_pill, CornerRadius::same(3), swatch_accent);

                    if selected {
                        let check_rect = Rect::from_center_size(
                            pos2(rect.max.x - 15.0, rect.min.y + 18.0),
                            Vec2::splat(12.0),
                        );
                        icons::paint_icon(
                            ui.painter(),
                            check_rect,
                            Icon::Check,
                            palette.primary_hover,
                        );
                    }

                    // Bottom preset label fitted cleanly inside tile at all zoom scales
                    let label_clip = Rect::from_min_max(
                        pos2(rect.min.x + 9.0, rect.min.y + 30.0),
                        pos2(rect.max.x - 8.0, rect.max.y - 4.0),
                    );
                    let fg = theme::lerp_rgba(
                        theme::TEXT_SECONDARY,
                        theme::TEXT_PRIMARY,
                        active_t.max(hover_t),
                    );
                    let full_galley = ui.painter().layout_no_wrap(
                        style.display_name().to_owned(),
                        FontId::proportional(11.5),
                        fg,
                    );
                    let (label_text, label_font) = if full_galley.size().x <= label_clip.width() {
                        (style.display_name(), FontId::proportional(11.5))
                    } else {
                        let compact_galley = ui.painter().layout_no_wrap(
                            style.display_name().to_owned(),
                            FontId::proportional(10.6),
                            fg,
                        );
                        if compact_galley.size().x <= label_clip.width() {
                            (style.display_name(), FontId::proportional(10.6))
                        } else {
                            (style.short_label(), FontId::proportional(11.5))
                        }
                    };
                    ui.painter()
                        .with_clip_rect(label_clip.intersect(ui.clip_rect()))
                        .text(
                            pos2(rect.min.x + 9.0, rect.max.y - 14.0),
                            Align2::LEFT_CENTER,
                            label_text,
                            label_font,
                            fg,
                        );
                }

                if resp.clicked() && !selected {
                    actions.push(UiAction::SetThemeStyle(style));
                }
            }
        });
        if row_idx + 1 < chunks.len() {
            ui.add_space(gap);
        }
    }
}

fn theme_style_description(style: ThemeStyle) -> &'static str {
    match style {
        ThemeStyle::AutoAlbum => "Adapts canvas & accents dynamically to active album art",
        ThemeStyle::PitchBlack => "True #000000 AMOLED canvas with crisp white accents",
        ThemeStyle::Monochrome => "Restrained graphite & platinum monochrome studio palette",
        ThemeStyle::ObsidianCrimson => "Signature Obsidian Dark canvas with crimson-coral accent",
        ThemeStyle::MidnightBlue => "Deep midnight indigo canvas with electric cobalt accent",
        ThemeStyle::EmeraldNight => "Dark forest obsidian canvas with luminous emerald accent",
        ThemeStyle::WarmAmber => "Warm analog tape obsidian canvas with amber gold accent",
        ThemeStyle::VioletSynth => "Nocturnal amethyst obsidian canvas with violet accent",
        ThemeStyle::RoseQuartz => "Velvet dark obsidian canvas with rose quartz accent",
        ThemeStyle::TealWave => "Deep ocean obsidian canvas with studio teal accent",
    }
}

// ============================================================================
// Card 2: Window & System
// ============================================================================

fn render_window_system_card(
    app: &YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    settings_card(
        ui,
        palette,
        "Window & System",
        "Tray behavior, startup automation, updates, and OS integration",
        |ui| {
            let close_to_tray = app.settings.close_to_tray;
            setting_row(
                ui,
                "Minimize to tray on close",
                "Closing the window keeps Resona running in the system tray / hidden icons",
                56.0,
                |ui| {
                    if studio_toggle(ui, palette, "toggle_close_to_tray", close_to_tray) {
                        actions.push(UiAction::SetCloseToTray(!close_to_tray));
                    }
                },
            );

            row_divider(ui, palette);

            let launch_at_login = app.settings.launch_at_login;
            let autostart_desc = if cfg!(target_os = "windows") {
                "Automatically start Resona when signing in to Windows (HKCU Run)"
            } else {
                "Automatically start Resona on desktop login (~/.config/autostart/resona.desktop)"
            };
            setting_row(ui, "Launch Resona at login", autostart_desc, 56.0, |ui| {
                if studio_toggle(ui, palette, "toggle_launch_at_login", launch_at_login) {
                    actions.push(UiAction::SetLaunchAtLogin(!launch_at_login));
                }
            });

            row_divider(ui, palette);

            let auto_updates = app.settings.auto_check_updates;
            setting_row(
                ui,
                "Check for updates on startup",
                "Check GitHub Releases automatically when Resona opens",
                56.0,
                |ui| {
                    if studio_toggle(ui, palette, "toggle_auto_updates", auto_updates) {
                        actions.push(UiAction::SetAutoCheckUpdates(!auto_updates));
                    }
                },
            );

            row_divider(ui, palette);

            let (status_desc, badge_label, badge_accent) = match app.desktop_integration {
                DesktopIntegrationStatus::InstalledSystem => (
                    "Installed via system package with native desktop entry & icons",
                    "System package",
                    true,
                ),
                DesktopIntegrationStatus::InstalledUser => (
                    if cfg!(target_os = "windows") {
                        "Installed in Start Menu, Desktop, and Apps & Features"
                    } else {
                        "Installed in Applications menu (~/.local/bin/resona)"
                    },
                    "Installed",
                    true,
                ),
                DesktopIntegrationStatus::Portable => (
                    "Running as a portable binary — install to register launcher shortcuts & icons",
                    "Portable",
                    false,
                ),
            };

            setting_row(ui, "Desktop integration", status_desc, 220.0, |ui| {
                // Inside `setting_row`'s right-to-left control layout: emit the action button
                // first so it aligns flush-right with the toggles above, with the status pill left of it.
                ui.spacing_mut().item_spacing.x = 8.0;
                if app.installing_app {
                    ui.label(
                        RichText::new("Updating…")
                            .size(12.0)
                            .color(theme::TEXT_SECONDARY),
                    );
                    ui.spinner();
                } else {
                    match app.desktop_integration {
                        DesktopIntegrationStatus::Portable => {
                            if action_button_with_icon(
                                ui,
                                palette,
                                Icon::Download,
                                "Install App",
                                true,
                            )
                            .clicked()
                            {
                                actions.push(UiAction::InstallDesktopApp);
                            }
                            compact_badge(ui, palette, badge_label, badge_accent);
                        }
                        DesktopIntegrationStatus::InstalledUser => {
                            if action_button_with_icon(
                                ui,
                                palette,
                                Icon::Trash,
                                "Uninstall",
                                false,
                            )
                            .clicked()
                            {
                                actions.push(UiAction::UninstallDesktopApp);
                            }
                            compact_badge(ui, palette, badge_label, badge_accent);
                        }
                        DesktopIntegrationStatus::InstalledSystem => {
                            compact_badge(ui, palette, badge_label, badge_accent);
                        }
                    }
                }
            });
        },
    );
}

// ============================================================================
// Card 3: Playback & Audio
// ============================================================================

fn render_playback_audio_card(
    app: &YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    settings_card(
        ui,
        palette,
        "Playback & Audio",
        "Stream quality preference, radio continuation, and audio pipeline",
        |ui| {
            let current_quality = app.settings.audio_quality;
            setting_row(
                ui,
                "Audio quality",
                current_quality.description(),
                224.0,
                |ui| {
                    if let Some(next_q) = quality_segmented_control(ui, palette, current_quality) {
                        actions.push(UiAction::SetAudioQuality(next_q));
                    }
                },
            );

            row_divider(ui, palette);

            let autoplay = app.settings.autoplay_radio;
            setting_row(
                ui,
                "Autoplay similar tracks when queue ends",
                "Automatically queue related YouTube Music radio tracks for continuous listening",
                56.0,
                |ui| {
                    if studio_toggle(ui, palette, "toggle_autoplay_radio", autoplay) {
                        actions.push(UiAction::SetAutoplayRadio(!autoplay));
                    }
                },
            );

            row_divider(ui, palette);

            let remember_vol = app.settings.remember_volume;
            setting_row(
                ui,
                "Remember volume between sessions",
                "Restore your last volume level and mute state on startup",
                56.0,
                |ui| {
                    if studio_toggle(ui, palette, "toggle_remember_volume", remember_vol) {
                        actions.push(UiAction::SetRememberVolume(!remember_vol));
                    }
                },
            );

            row_divider(ui, palette);

            let vol_pct = (app.snapshot.volume * 100.0).round() as u32;
            let (status_label, status_accent) = match &app.snapshot.status {
                PlaybackStatus::Playing => (
                    if app.snapshot.muted {
                        "Playing · Muted".to_owned()
                    } else {
                        format!("Playing · {vol_pct}%")
                    },
                    true,
                ),
                PlaybackStatus::Buffering => ("Buffering…".to_owned(), true),
                PlaybackStatus::Paused => (
                    if app.snapshot.muted {
                        "Paused · Muted".to_owned()
                    } else {
                        format!("Paused · {vol_pct}%")
                    },
                    false,
                ),
                PlaybackStatus::Stopped => (
                    if app.snapshot.muted {
                        "Idle · Muted".to_owned()
                    } else {
                        format!("Idle · {vol_pct}%")
                    },
                    false,
                ),
                PlaybackStatus::Error(_) => ("Audio Error".to_owned(), false),
            };

            setting_row(
                ui,
                "Audio backend",
                audio_engine::audio_backend_summary(),
                180.0,
                |ui| {
                    compact_badge(ui, palette, &status_label, status_accent);
                },
            );
        },
    );
}

// ============================================================================
// Card 4: Account & Storage
// ============================================================================

fn render_account_storage_card(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    let cache_stats = app.art_cache.stats();
    let config_display = formatted_config_dir();

    settings_card(
        ui,
        palette,
        "Account & Storage",
        "YouTube Music session, GPU artwork cache, and local settings files",
        |ui| {
            // Account summary row
            let account_row_w = ui.available_width();
            let account_text_w = (account_row_w - 48.0 - 120.0 - 16.0).max(160.0);
            ui.horizontal(|ui| {
                if let Some(account) = app.account.clone() {
                    let (avatar_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(38.0), Sense::hover());
                    if let Some(url) = account.avatar_url.as_deref() {
                        app.art_cache.paint_thumbnail(
                            ui,
                            avatar_rect,
                            Some(url),
                            CornerRadius::same(19),
                            &account.name,
                        );
                    } else {
                        ui.painter().circle(
                            avatar_rect.center(),
                            19.0,
                            palette.bg_hover,
                            Stroke::new(1.0_f32, palette.border_strong),
                        );
                        let ir = Rect::from_center_size(avatar_rect.center(), Vec2::splat(16.0));
                        icons::paint_icon(ui.painter(), ir, Icon::User, theme::TEXT_SECONDARY);
                    }

                    ui.add_space(10.0);

                    ui.allocate_ui_with_layout(
                        vec2(account_text_w, 0.0),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_width(account_text_w);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&account.name)
                                        .size(13.8)
                                        .strong()
                                        .color(theme::TEXT_PRIMARY),
                                );
                                theme::badge(ui, palette, "Connected", true);
                            });
                            let sub = account
                                .handle
                                .as_deref()
                                .unwrap_or("Signed in to YouTube Music");
                            ui.add(
                                egui::Label::new(
                                    RichText::new(sub).size(12.0).color(theme::TEXT_SECONDARY),
                                )
                                .wrap(),
                            );
                        },
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if action_button_with_icon(ui, palette, Icon::SignOut, "Sign out", false)
                            .clicked()
                        {
                            actions.push(UiAction::SignOut);
                        }
                    });
                } else {
                    let (avatar_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(38.0), Sense::hover());
                    ui.painter().circle(
                        avatar_rect.center(),
                        19.0,
                        palette.bg_hover,
                        Stroke::new(1.0_f32, palette.border_strong),
                    );
                    let ir = Rect::from_center_size(avatar_rect.center(), Vec2::splat(16.0));
                    icons::paint_icon(ui.painter(), ir, Icon::User, theme::TEXT_SECONDARY);

                    ui.add_space(10.0);

                    ui.allocate_ui_with_layout(
                        vec2(account_text_w, 0.0),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_width(account_text_w);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(
                                RichText::new("Guest Mode")
                                    .size(13.8)
                                    .strong()
                                    .color(theme::TEXT_PRIMARY),
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new(
                                        "Sign in with Google for Liked Songs, Playlists, and 256 kbps audio",
                                    )
                                    .size(12.0)
                                    .color(theme::TEXT_SECONDARY),
                                )
                                .wrap(),
                            );
                        },
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if action_button_with_icon(ui, palette, Icon::SignIn, "Sign in", true)
                            .clicked()
                        {
                            actions.push(UiAction::OpenAuthModal);
                        }
                    });
                }
            });

            row_divider(ui, palette);

            // Album art cache row
            let cache_desc = format!(
                "{} / {} GPU textures · {} VRAM · {} cached color palettes",
                cache_stats.texture_count,
                cache_stats.max_textures,
                cache_stats.vram_display(),
                cache_stats.palette_count,
            );
            setting_row(ui, "Album artwork cache", &cache_desc, 190.0, |ui| {
                if action_button_with_icon(
                    ui,
                    palette,
                    Icon::Trash,
                    "Clear artwork cache",
                    false,
                )
                .clicked()
                {
                    actions.push(UiAction::ClearArtworkCache);
                }
            });

            row_divider(ui, palette);

            // Config folder row
            setting_row(ui, "Configuration folder", &config_display, 190.0, |ui| {
                if action_button_with_icon(
                    ui,
                    palette,
                    Icon::Folder,
                    "Open config folder",
                    false,
                )
                .clicked()
                {
                    actions.push(UiAction::OpenConfigFolder);
                }
            });
        },
    );
}

// ============================================================================
// Card 5: Keyboard Shortcuts
// ============================================================================

fn render_shortcuts_card(ui: &mut Ui, palette: &AlbumPalette) {
    settings_card(
        ui,
        palette,
        "Keyboard Shortcuts",
        "Playback transport, volume, and workspace navigation",
        |ui| {
            let half = KEYBOARD_SHORTCUTS.len().div_ceil(2);
            let left_col = &KEYBOARD_SHORTCUTS[..half];
            let right_col = &KEYBOARD_SHORTCUTS[half..];
            let avail_w = ui.available_width();
            let use_two_cols = avail_w >= 720.0;

            if use_two_cols {
                let gutter = 24.0;
                let col_w = ((avail_w - gutter) * 0.5).max(180.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gutter;
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.spacing_mut().item_spacing.y = 6.0;
                        for (label, key) in left_col {
                            render_shortcut_row(ui, palette, label, key);
                        }
                    });
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.spacing_mut().item_spacing.y = 6.0;
                        for (label, key) in right_col {
                            render_shortcut_row(ui, palette, label, key);
                        }
                    });
                });
            } else {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for (label, key) in KEYBOARD_SHORTCUTS {
                        render_shortcut_row(ui, palette, label, key);
                    }
                });
            }
        },
    );
}

fn render_shortcut_row(ui: &mut Ui, palette: &AlbumPalette, action_label: &str, keys: &str) {
    Frame::new()
        .fill(palette.bg_sidebar)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(11, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let font_id = FontId::monospace(11.0);
            let galley = ui
                .painter()
                .layout_no_wrap(keys.to_owned(), font_id, theme::TEXT_PRIMARY);
            let key_size = vec2((galley.size().x + 14.0).max(28.0), 20.0);
            let label_max_w = (ui.available_width() - key_size.x - 10.0).max(80.0);
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(label_max_w, key_size.y),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(action_label)
                                    .size(12.5)
                                    .color(theme::TEXT_SECONDARY),
                            )
                            .truncate(),
                        );
                    },
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (rect, _) = ui.allocate_exact_size(key_size, Sense::hover());
                    if ui.is_rect_visible(rect) {
                        ui.painter().rect(
                            rect,
                            CornerRadius::same(5),
                            palette.bg_canvas,
                            Stroke::new(1.0_f32, palette.border_strong),
                            StrokeKind::Inside,
                        );
                        let pos = pos2(
                            rect.center().x - galley.size().x * 0.5,
                            rect.center().y - galley.size().y * 0.5,
                        );
                        ui.painter()
                            .galley_with_override_text_color(pos, galley, theme::TEXT_PRIMARY);
                    }
                });
            });
        });
}

// ============================================================================
// Card 6: About Resona
// ============================================================================

fn render_about_card(
    app: &YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    Frame::new()
        .fill(palette.bg_surface)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(CornerRadius::same(theme::PANEL_RADIUS))
        .inner_margin(Margin::symmetric(20, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let about_w = ui.available_width();
            let stacked_actions = about_w < 610.0;
            let about_text_w = if stacked_actions {
                (about_w - 56.0 - 12.0).max(160.0)
            } else {
                (about_w - 56.0 - 330.0 - 16.0).max(180.0)
            };

            let render_about_actions = |ui: &mut Ui, actions: &mut Vec<UiAction>| {
                ui.spacing_mut().item_spacing.x = 8.0;

                if action_button_with_icon(ui, palette, Icon::ExternalLink, "GitHub", false)
                    .on_hover_text(REPO_URL)
                    .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(REPO_URL));
                }

                match app.update_status.clone() {
                    UpdateUiStatus::Checking => {
                        ui.label(
                            RichText::new("Checking…")
                                .size(12.0)
                                .color(theme::TEXT_SECONDARY),
                        );
                        ui.spinner();
                    }
                    UpdateUiStatus::Available(release) => {
                        if action_button_with_icon(
                            ui,
                            palette,
                            Icon::Download,
                            &format!("Install v{}", release.version),
                            true,
                        )
                        .clicked()
                        {
                            actions.push(UiAction::InstallAvailableUpdate);
                        }
                    }
                    UpdateUiStatus::Downloading { version, stage, .. } => {
                        ui.label(
                            RichText::new(format!("Updating v{version} ({stage})"))
                                .size(12.0)
                                .monospace()
                                .color(palette.primary_hover),
                        );
                        ui.spinner();
                    }
                    UpdateUiStatus::Applying => {
                        ui.label(
                            RichText::new("Restarting…")
                                .size(12.0)
                                .color(palette.primary_hover),
                        );
                        ui.spinner();
                    }
                    UpdateUiStatus::UpToDate => {
                        if action_button_with_icon(
                            ui,
                            palette,
                            Icon::Refresh,
                            "Check for updates",
                            false,
                        )
                        .clicked()
                        {
                            actions.push(UiAction::CheckForUpdates);
                        }
                        compact_badge(ui, palette, "Up to date", false);
                    }
                    UpdateUiStatus::Idle => {
                        if action_button_with_icon(
                            ui,
                            palette,
                            Icon::Refresh,
                            "Check for updates",
                            false,
                        )
                        .clicked()
                        {
                            actions.push(UiAction::CheckForUpdates);
                        }
                    }
                }
            };

            ui.horizontal(|ui| {
                // Brand icon with subtle accent halo
                let (logo_rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                ui.painter().rect_filled(
                    logo_rect.expand(2.0),
                    CornerRadius::same(12),
                    palette.primary_alpha(38),
                );
                if let Some(tex) = &app.brand_icon_texture {
                    Image::from_texture(SizedTexture::new(tex.id(), logo_rect.size()))
                        .corner_radius(CornerRadius::same(10))
                        .paint_at(ui, logo_rect);
                } else {
                    ui.painter()
                        .rect_filled(logo_rect, CornerRadius::same(10), palette.primary);
                    let play_rect = Rect::from_center_size(
                        logo_rect.center() + vec2(1.0, 0.0),
                        Vec2::splat(18.0),
                    );
                    icons::paint_icon(ui.painter(), play_rect, Icon::Play, palette.on_primary);
                }

                ui.add_space(12.0);

                ui.allocate_ui_with_layout(
                    vec2(about_text_w, 0.0),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.set_width(about_text_w);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Resona")
                                    .size(16.5)
                                    .strong()
                                    .color(theme::TEXT_PRIMARY),
                            );
                            theme::badge(
                                ui,
                                palette,
                                &format!("v{}", updater::CURRENT_VERSION),
                                true,
                            );
                        });
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "Native YouTube Music Studio · Pure-Rust audio & Obsidian Studio UI",
                                )
                                .size(12.0)
                                .color(theme::TEXT_SECONDARY),
                            )
                            .wrap(),
                        );
                    },
                );

                if !stacked_actions {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        render_about_actions(ui, actions);
                    });
                }
            });

            if stacked_actions {
                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    render_about_actions(ui, actions);
                });
            }
        });
}

// ============================================================================
// Reusable Obsidian Studio Settings Primitives
// ============================================================================

fn settings_card(
    ui: &mut Ui,
    palette: &AlbumPalette,
    title: &str,
    subtitle: &str,
    add_contents: impl FnOnce(&mut Ui),
) {
    Frame::new()
        .fill(palette.bg_surface)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(CornerRadius::same(theme::PANEL_RADIUS))
        .inner_margin(Margin::symmetric(20, 15))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;

            ui.label(
                RichText::new(title)
                    .size(15.5)
                    .strong()
                    .color(theme::TEXT_PRIMARY),
            );
            ui.add_space(2.0);
            ui.label(RichText::new(subtitle).size(12.0).color(theme::TEXT_MUTED));
            ui.add_space(12.0);

            add_contents(ui);
        });
}

fn row_divider(ui: &mut Ui, palette: &AlbumPalette) {
    ui.add_space(9.0);
    let avail_w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(avail_w, 1.0), Sense::hover());
    ui.painter().line_segment(
        [
            pos2(rect.min.x, rect.center().y),
            pos2(rect.max.x, rect.center().y),
        ],
        Stroke::new(1.0_f32, palette.border_subtle),
    );
    ui.add_space(9.0);
}

fn setting_row(
    ui: &mut Ui,
    title: &str,
    description: &str,
    control_reserve_w: f32,
    add_control: impl FnOnce(&mut Ui),
) {
    let total_w = ui.available_width();
    let text_w = (total_w - control_reserve_w - 16.0).max(160.0);

    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(text_w, 0.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.set_width(text_w);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(
                    egui::Label::new(
                        RichText::new(title)
                            .size(13.5)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    )
                    .wrap(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(description)
                            .size(12.0)
                            .color(theme::TEXT_SECONDARY),
                    )
                    .wrap(),
                );
            },
        );

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            add_control(ui);
        });
    });
}

/// Tactile pill toggle switch matching Resona's Obsidian Studio aesthetic.
fn studio_toggle(
    ui: &mut Ui,
    palette: &AlbumPalette,
    id_salt: &str,
    checked: bool,
) -> bool {
    let size = vec2(42.0, 23.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let t = anim::toggle_t(ui.ctx(), ui.id().with(id_salt), checked);
        let hover_t = anim::hover_t(ui.ctx(), resp.id.with("tog_h"), resp.hovered());

        let track_fill = theme::blend_rgb(palette.bg_hover, palette.primary, t);
        let rest_stroke = theme::blend_rgb(palette.border_strong, palette.primary, t);
        let hover_stroke =
            theme::blend_rgb(palette.border_strong, palette.primary_hover, t.max(0.35));
        let stroke_color = theme::blend_rgb(rest_stroke, hover_stroke, hover_t);
        let radius = CornerRadius::same((size.y * 0.5).round() as u8);
        ui.painter().rect(
            rect,
            radius,
            track_fill,
            Stroke::new(1.0_f32, stroke_color),
            StrokeKind::Inside,
        );

        let knob_r = 8.0 * anim::press_scale(ui.ctx(), resp.id.with("tog_p"), resp.is_pointer_button_down_on());
        let x_off = rect.min.x + 8.0 + 3.5;
        let x_on = rect.max.x - 8.0 - 3.5;
        let knob_center = pos2(x_off + (x_on - x_off) * t, rect.center().y);
        let knob_color = theme::blend_rgb(theme::TEXT_SECONDARY, palette.on_primary, t);
        ui.painter().circle_filled(knob_center, knob_r, knob_color);
    }

    resp.clicked()
}

/// Obsidian segmented pill selector for `AudioQuality` (fixed height & strict left-to-right order).
fn quality_segmented_control(
    ui: &mut Ui,
    palette: &AlbumPalette,
    current: AudioQuality,
) -> Option<AudioQuality> {
    let mut selected_next = None;
    let seg_w = 66.0;
    let seg_h = 26.0;
    let pad = 3.0;
    let gap = 3.0;
    let count = AudioQuality::ALL.len() as f32;
    let total_w = pad * 2.0 + seg_w * count + gap * (count - 1.0);
    let total_h = pad * 2.0 + seg_h;

    let (rail_rect, _) = ui.allocate_exact_size(vec2(total_w, total_h), Sense::hover());
    if ui.is_rect_visible(rail_rect) {
        ui.painter().rect(
            rail_rect,
            CornerRadius::same(9),
            palette.bg_canvas,
            Stroke::new(1.0_f32, palette.border_subtle),
            StrokeKind::Inside,
        );
    }

    for (idx, &q) in AudioQuality::ALL.iter().enumerate() {
        let x = rail_rect.min.x + pad + idx as f32 * (seg_w + gap);
        let seg_rect = Rect::from_min_size(pos2(x, rail_rect.min.y + pad), vec2(seg_w, seg_h));
        let resp = ui
            .interact(seg_rect, ui.id().with(("audio_quality_seg", idx)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(q.description());

        let active = current == q;
        if ui.is_rect_visible(seg_rect) {
            let hover_t = anim::hover_t(ui.ctx(), resp.id.with("qseg_h"), resp.hovered());
            let active_t = anim::active_t(ui.ctx(), resp.id.with("qseg_a"), active);

            if hover_t > 0.01 && active_t < 0.99 {
                ui.painter().rect_filled(
                    seg_rect,
                    CornerRadius::same(7),
                    theme::with_alpha(
                        palette.bg_hover,
                        (hover_t * (1.0 - active_t) * 255.0).round() as u8,
                    ),
                );
            }
            if active_t > 0.01 {
                ui.painter().rect(
                    seg_rect,
                    CornerRadius::same(7),
                    theme::with_alpha(palette.primary_soft, (active_t * 255.0).round() as u8),
                    Stroke::new(
                        1.0_f32,
                        theme::with_alpha(palette.primary, (active_t * 255.0).round() as u8),
                    ),
                    StrokeKind::Inside,
                );
            }
            let fg = theme::lerp_rgba(
                theme::TEXT_SECONDARY,
                theme::TEXT_PRIMARY,
                active_t.max(hover_t),
            );
            ui.painter().text(
                seg_rect.center(),
                Align2::CENTER_CENTER,
                q.display_name(),
                FontId::proportional(12.2),
                fg,
            );
        }

        if resp.clicked() && !active {
            selected_next = Some(q);
        }
    }

    selected_next
}

/// Compact Obsidian Studio action button with leading crisp vector icon.
fn action_button_with_icon(
    ui: &mut Ui,
    palette: &AlbumPalette,
    icon: Icon,
    label: &str,
    accent: bool,
) -> Response {
    let font_id = FontId::proportional(12.4);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font_id, Color32::WHITE);
    let btn_w = (galley.size().x + 42.0).max(86.0);
    let btn_h = 30.0;

    let (rect, resp) = ui.allocate_exact_size(vec2(btn_w, btn_h), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let hover_t = anim::hover_t(ui.ctx(), resp.id.with("act_btn_h"), resp.hovered());
        let (fill, border, fg) = if accent {
            (
                theme::blend_rgb(palette.primary, palette.primary_hover, hover_t),
                palette.primary_hover,
                palette.on_primary,
            )
        } else {
            (
                theme::blend_rgb(palette.bg_sidebar, palette.bg_hover, hover_t),
                theme::blend_rgb(palette.border_subtle, palette.border_strong, hover_t),
                theme::lerp_rgba(theme::TEXT_SECONDARY, theme::TEXT_PRIMARY, hover_t),
            )
        };

        ui.painter().rect(
            rect,
            CornerRadius::same(8),
            fill,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );

        let icon_rect = Rect::from_center_size(
            pos2(rect.min.x + 16.0, rect.center().y),
            Vec2::splat(13.0),
        );
        icons::paint_icon(ui.painter(), icon_rect, icon, fg);

        let text_pos = pos2(rect.min.x + 29.0, rect.center().y - galley.size().y * 0.5);
        ui.painter()
            .galley_with_override_text_color(text_pos, galley, fg);
    }

    resp
}

/// Fixed-height pill badge that never stretches vertically inside `right_to_left` rows.
fn compact_badge(ui: &mut Ui, palette: &AlbumPalette, text: &str, accent: bool) {
    let (fill, stroke_color, fg) = if accent {
        (palette.primary_soft, palette.primary, palette.primary_hover)
    } else {
        (
            palette.bg_hover,
            palette.border_subtle,
            theme::TEXT_SECONDARY,
        )
    };
    let font_id = FontId::proportional(11.2);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font_id, fg);
    let size = vec2((galley.size().x + 20.0).max(48.0), 22.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter().rect(
            rect,
            CornerRadius::same(11),
            fill,
            Stroke::new(1.0_f32, stroke_color),
            StrokeKind::Inside,
        );
        let text_pos = pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter()
            .galley_with_override_text_color(text_pos, galley, fg);
    }
}

fn formatted_config_dir() -> String {
    let Ok(dir) = ytm_api::auth::config_dir() else {
        return "Local user configuration directory".to_owned();
    };
    if let Some(base) = directories::BaseDirs::new() {
        if let Ok(rel) = dir.strip_prefix(base.home_dir()) {
            return format!("~/{}", rel.display());
        }
    }
    dir.display().to_string()
}

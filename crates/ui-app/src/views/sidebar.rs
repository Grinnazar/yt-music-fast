use egui::load::SizedTexture;
use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, Frame, Id, Image, Layout, Margin, Order,
    Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::anim;
use crate::app::{NavTab, UiAction, UpdateUiStatus, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme::{self, AlbumPalette, ThemeStyle};
use crate::updater;

/// Slim 224px left navigation rail tinted subtly by the active album art palette.
pub fn render(app: &mut YtMusicApp, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
    let palette = app.palette();

    egui::SidePanel::left("sidebar_rail")
        .exact_width(theme::SIDEBAR_WIDTH)
        .resizable(false)
        .frame(
            Frame::new()
                .fill(palette.bg_sidebar)
                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                .inner_margin(Margin::symmetric(10, 10)),
        )
        .show(ctx, |ui| {
            // Brand header with embedded Resona app icon
            ui.horizontal(|ui| {
                let (logo_rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                ui.painter().rect_filled(
                    logo_rect.expand(1.5),
                    CornerRadius::same(9),
                    palette.primary_alpha(38),
                );
                if let Some(tex) = &app.brand_icon_texture {
                    Image::from_texture(SizedTexture::new(tex.id(), logo_rect.size()))
                        .corner_radius(CornerRadius::same(7))
                        .paint_at(ui, logo_rect);
                } else {
                    ui.painter()
                        .rect_filled(logo_rect, CornerRadius::same(7), palette.primary);
                    let play_rect = Rect::from_center_size(
                        logo_rect.center() + vec2(1.0, 0.0),
                        Vec2::splat(12.0),
                    );
                    icons::paint_icon(ui.painter(), play_rect, Icon::Play, palette.on_primary);
                }

                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(
                        RichText::new("Resona")
                            .size(15.0)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.label(
                        RichText::new("NATIVE MUSIC STUDIO")
                            .size(8.8)
                            .color(theme::TEXT_MUTED),
                    );
                });
            });

            ui.add_space(8.0);

            // Reserve exact bottom space for Account + optional Install + Style + Version/Update
            // so bottom controls NEVER clip even on compact 960×540 logical (1.25× Wayland) viewports.
            let show_install_btn = !app.installed_as_app && !app.demo_mode;
            let footer_key = (
                "sidebar_bottom_h_v2",
                app.account.is_some(),
                show_install_btn,
                matches!(
                    app.update_status,
                    UpdateUiStatus::Available(_) | UpdateUiStatus::Downloading { .. }
                ),
            );
            let card_h_id = ui.id().with(footer_key);
            let default_bottom_h = if app.account.is_some() { 112.0 } else { 126.0 }
                + if show_install_btn { 30.0 } else { 0.0 };
            let prev_bottom_h = ui
                .ctx()
                .data_mut(|d| d.get_temp::<f32>(card_h_id))
                .unwrap_or(default_bottom_h);
            let nav_max_h = (ui.available_height() - prev_bottom_h - 6.0).max(84.0);
            // Tighten nav row rhythm gracefully on compact/high-zoom viewports (e.g. 150% scale)
            // so all 7 nav destinations (including Settings) stay visible without clipping.
            let compact_nav = nav_max_h < 296.0;
            let nav_item_h = if compact_nav { 25.0 } else { 29.0 };
            let section_gap = if compact_nav { 3.0 } else { 6.0 };
            let caption_gap = if compact_nav { 1.0 } else { 2.0 };

            // Scrollable navigation region (never overflows or pushes footer off-screen)
            egui::ScrollArea::vertical()
                .id_salt("sidebar_nav_scroll")
                .max_height(nav_max_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = if compact_nav { 1.0 } else { 2.0 };

                    section_caption(ui, "LIBRARY");
                    ui.add_space(caption_gap);

                    nav_item(
                        ui,
                        &palette,
                        Icon::Home,
                        "Discover",
                        app.active_tab == NavTab::Discover,
                        None,
                        nav_item_h,
                        || actions.push(UiAction::Navigate(NavTab::Discover)),
                    );
                    nav_item(
                        ui,
                        &palette,
                        if app.active_tab == NavTab::LikedSongs {
                            Icon::HeartFilled
                        } else {
                            Icon::Heart
                        },
                        "Liked Songs",
                        app.active_tab == NavTab::LikedSongs,
                        None,
                        nav_item_h,
                        || actions.push(UiAction::Navigate(NavTab::LikedSongs)),
                    );
                    nav_item(
                        ui,
                        &palette,
                        Icon::Playlist,
                        "Playlists",
                        app.active_tab == NavTab::Playlists,
                        None,
                        nav_item_h,
                        || actions.push(UiAction::Navigate(NavTab::Playlists)),
                    );
                    nav_item(
                        ui,
                        &palette,
                        Icon::Search,
                        "Search",
                        app.active_tab == NavTab::Search,
                        Some("Ctrl+F"),
                        nav_item_h,
                        || actions.push(UiAction::Navigate(NavTab::Search)),
                    );

                    // Contextual Artist indicator when viewing an Artist page
                    if app.active_tab == NavTab::Artist {
                        let artist_label = app
                            .artist_page
                            .detail
                            .as_ref()
                            .map(|d| d.name.as_str())
                            .filter(|s| !s.is_empty())
                            .or_else(|| {
                                let req = app.artist_page.requested_name.as_str();
                                if req.is_empty() { None } else { Some(req) }
                            })
                            .unwrap_or("Artist");
                        nav_item(
                            ui,
                            &palette,
                            Icon::Artist,
                            artist_label,
                            true,
                            None,
                            nav_item_h,
                            || {},
                        );
                    }

                    ui.add_space(section_gap);
                    section_caption(ui, "NOW PLAYING");
                    ui.add_space(caption_gap);

                    let karaoke_active =
                        app.active_tab == NavTab::Karaoke || app.show_karaoke_panel;
                    nav_item(
                        ui,
                        &palette,
                        Icon::Microphone,
                        "Karaoke Lyrics",
                        karaoke_active,
                        Some("L"),
                        nav_item_h,
                        || actions.push(UiAction::OpenFullKaraoke),
                    );

                    let queue_badge = if app.snapshot.queue.is_empty() {
                        None
                    } else {
                        Some(app.snapshot.queue.len().to_string())
                    };
                    nav_item(
                        ui,
                        &palette,
                        Icon::Queue,
                        "Up Next Queue",
                        app.show_queue_drawer,
                        queue_badge.as_deref(),
                        nav_item_h,
                        || actions.push(UiAction::ToggleQueueDrawer),
                    );

                    ui.add_space(section_gap);
                    section_caption(ui, "SYSTEM");
                    ui.add_space(caption_gap);

                    nav_item(
                        ui,
                        &palette,
                        Icon::Settings,
                        "Settings",
                        app.active_tab == NavTab::Settings,
                        Some("Ctrl+,"),
                        nav_item_h,
                        || actions.push(UiAction::Navigate(NavTab::Settings)),
                    );
                });

            ui.add_space(6.0);

            let bottom_resp = ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                render_account_card(app, ui, &palette, actions);
                if show_install_btn {
                    render_install_app_button(app, ui, &palette, actions);
                }
                render_sidebar_footer(app, ui, &palette, actions);
            });
            let actual_h = bottom_resp.response.rect.height();
            ui.ctx().data_mut(|d| d.insert_temp(card_h_id, actual_h));
            if (actual_h - prev_bottom_h).abs() > 0.5 {
                ui.ctx().request_repaint();
            }
        });
}

/// Floating Theme Style picker popover displayed beside the sidebar Style pill.
pub fn render_style_picker_popover(
    app: &YtMusicApp,
    ctx: &egui::Context,
    actions: &mut Vec<UiAction>,
) {
    let palette = app.palette();
    let screen = ctx.content_rect();
    let pop_w = 238.0;
    let max_pop_h = (screen.height() - theme::PLAYER_BAR_HEIGHT - 24.0).max(160.0);
    let est_h = 392.0_f32.min(max_pop_h);
    let list_max_h = (max_pop_h - 68.0).max(96.0);

    let anchor_y = app
        .style_button_rect
        .map(|r| r.max.y - est_h)
        .unwrap_or(screen.max.y - theme::PLAYER_BAR_HEIGHT - est_h - 14.0);
    let max_y = (screen.max.y - theme::PLAYER_BAR_HEIGHT - est_h - 12.0).max(screen.min.y + 12.0);
    let pop_pos = pos2(
        theme::SIDEBAR_WIDTH + 10.0,
        anchor_y.clamp(screen.min.y + 12.0, max_y),
    );

    let area_resp = egui::Area::new(Id::new("theme_style_picker_popover"))
        .fixed_pos(pop_pos)
        .order(Order::Foreground)
        .fade_in(false)
        .show(ctx, |ui| {
            Frame::new()
                .fill(palette.bg_surface)
                .stroke(Stroke::new(1.0_f32, palette.border_strong))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(12, 11))
                .shadow(egui::Shadow {
                    offset: [0, 8],
                    blur: 24,
                    spread: 2,
                    color: Color32::from_black_alpha(150),
                })
                .show(ui, |ui| {
                    ui.set_min_width(pop_w - 24.0);
                    ui.set_max_width(pop_w - 24.0);

                    // Header row
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(
                                RichText::new("Theme Style")
                                    .size(13.5)
                                    .strong()
                                    .color(theme::TEXT_PRIMARY),
                            );
                            ui.label(
                                RichText::new("Follow album art or pick a palette")
                                    .size(10.8)
                                    .color(theme::TEXT_MUTED),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                            if icons::icon_button(
                                ui,
                                Icon::Close,
                                22.0,
                                10.5,
                                theme::TEXT_MUTED,
                                theme::TEXT_PRIMARY,
                                None,
                                "Close (Esc)",
                            )
                            .clicked()
                            {
                                actions.push(UiAction::CloseStylePicker);
                            }
                        });
                    });

                    ui.add_space(8.0);
                    egui::ScrollArea::vertical()
                        .id_salt("style_picker_scroll")
                        .max_height(list_max_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;

                            for &style in ThemeStyle::ALL {
                                let selected = app.theme_style == style;
                                let w = ui.available_width();
                                let (row_rect, resp) =
                                    ui.allocate_exact_size(vec2(w, 29.0), Sense::click());
                                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

                                if ui.is_rect_visible(row_rect) {
                                    let hovered = resp.hovered();
                                    let hover_t =
                                        anim::hover_t(ui.ctx(), resp.id.with("sty_h"), hovered);
                                    let sel_t =
                                        anim::active_t(ui.ctx(), resp.id.with("sty_s"), selected);

                                    if sel_t > 0.01 {
                                        ui.painter().rect(
                                            row_rect,
                                            CornerRadius::same(8),
                                            theme::with_alpha(
                                                palette.primary_soft,
                                                (sel_t * 255.0).round() as u8,
                                            ),
                                            Stroke::new(
                                                1.0_f32,
                                                theme::with_alpha(
                                                    palette.primary,
                                                    (sel_t * 255.0).round() as u8,
                                                ),
                                            ),
                                            StrokeKind::Inside,
                                        );
                                    }
                                    if hover_t > 0.01 && sel_t < 0.99 {
                                        ui.painter().rect_filled(
                                            row_rect,
                                            CornerRadius::same(8),
                                            theme::with_alpha(
                                                palette.bg_hover,
                                                (hover_t * (1.0 - sel_t) * 235.0).round() as u8,
                                            ),
                                        );
                                    }

                                    let swatch_center =
                                        pos2(row_rect.min.x + 17.0, row_rect.center().y);
                                    paint_theme_swatch(
                                        ui.painter(),
                                        swatch_center,
                                        7.0,
                                        style,
                                        &palette,
                                    );

                                    let text_color = theme::lerp_rgba(
                                        theme::TEXT_SECONDARY,
                                        theme::TEXT_PRIMARY,
                                        sel_t.max(hover_t),
                                    );
                                    ui.painter().text(
                                        pos2(row_rect.min.x + 33.0, row_rect.center().y),
                                        Align2::LEFT_CENTER,
                                        style.display_name(),
                                        egui::FontId::proportional(12.2),
                                        text_color,
                                    );

                                    if sel_t > 0.02 {
                                        let check_rect = Rect::from_center_size(
                                            pos2(row_rect.max.x - 15.0, row_rect.center().y),
                                            Vec2::splat(12.0 * (0.85 + 0.15 * sel_t)),
                                        );
                                        icons::paint_icon(
                                            ui.painter(),
                                            check_rect,
                                            Icon::Check,
                                            theme::with_alpha(
                                                palette.primary_hover,
                                                (sel_t * 255.0).round() as u8,
                                            ),
                                        );
                                    }
                                }

                                if resp.clicked() {
                                    actions.push(UiAction::SetThemeStyle(style));
                                }
                            }
                        });
                });
        });

    // Dismiss popover when user clicks anywhere outside both the popover and its toggle button.
    let clicked_outside = ctx.input(|i| {
        if !i.pointer.any_pressed() {
            return false;
        }
        let Some(pos) = i.pointer.interact_pos() else {
            return false;
        };
        let in_pop = area_resp.response.rect.contains(pos);
        let in_btn = app
            .style_button_rect
            .is_some_and(|btn_rect| btn_rect.contains(pos));
        !in_pop && !in_btn
    });
    if clicked_outside {
        actions.push(UiAction::CloseStylePicker);
    }
}

fn render_install_app_button(
    app: &YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 28.0), Sense::click());
    let resp = resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Install Resona to Start Menu / Applications with icon");

    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered() && !app.installing_app;
        let hover_t = anim::hover_t(ui.ctx(), resp.id.with("inst_h"), hovered);
        let bg = theme::blend_rgb(palette.bg_surface, palette.primary_soft, hover_t);
        let border = theme::blend_rgb(palette.border_subtle, palette.primary, hover_t);
        ui.painter().rect(
            rect,
            CornerRadius::same(8),
            bg,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );

        let icon_rect = Rect::from_center_size(
            pos2(rect.min.x + 18.0, rect.center().y),
            Vec2::splat(13.0),
        );
        icons::paint_icon(
            ui.painter(),
            icon_rect,
            Icon::Download,
            theme::lerp_rgba(theme::TEXT_SECONDARY, palette.primary_hover, hover_t),
        );

        let label = if app.installing_app {
            "Installing App…"
        } else {
            "Install App"
        };
        ui.painter().text(
            pos2(rect.min.x + 32.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(11.8),
            theme::TEXT_PRIMARY,
        );
    }

    if resp.clicked() && !app.installing_app {
        actions.push(UiAction::InstallDesktopApp);
    }
}

fn render_sidebar_footer(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    // 1. Compact Style swatch selector button
    let w = ui.available_width();
    let (style_rect, style_resp) = ui.allocate_exact_size(vec2(w, 27.0), Sense::click());
    app.style_button_rect = Some(style_rect);
    let style_resp = style_resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Change color style or follow album art");

    if ui.is_rect_visible(style_rect) {
        let active = app.show_style_picker;
        let hovered = style_resp.hovered();
        let active_t = anim::active_t(ui.ctx(), style_resp.id.with("st_a"), active);
        let hover_t = anim::hover_t(ui.ctx(), style_resp.id.with("st_h"), hovered);
        let base_bg = theme::blend_rgb(palette.bg_surface, palette.bg_hover, hover_t);
        let bg = theme::blend_rgb(base_bg, palette.primary_soft, active_t);
        let base_border = theme::blend_rgb(palette.border_subtle, palette.border_strong, hover_t);
        let border = theme::blend_rgb(base_border, palette.primary, active_t);
        ui.painter().rect(
            style_rect,
            CornerRadius::same(8),
            bg,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );

        let swatch_center = pos2(style_rect.min.x + 16.0, style_rect.center().y);
        paint_theme_swatch(ui.painter(), swatch_center, 6.5, app.theme_style, palette);

        ui.painter().text(
            pos2(style_rect.min.x + 30.0, style_rect.center().y),
            Align2::LEFT_CENTER,
            "Style",
            egui::FontId::proportional(11.2),
            theme::TEXT_MUTED,
        );
        ui.painter().text(
            pos2(style_rect.max.x - 24.0, style_rect.center().y),
            Align2::RIGHT_CENTER,
            app.theme_style.short_label(),
            egui::FontId::proportional(11.5),
            theme::TEXT_PRIMARY,
        );

        let chev_rect = Rect::from_center_size(
            pos2(style_rect.max.x - 13.0, style_rect.center().y),
            Vec2::splat(11.0),
        );
        icons::paint_icon(
            ui.painter(),
            chev_rect,
            if app.show_style_picker {
                Icon::ChevronDown
            } else {
                Icon::ChevronUp
            },
            theme::TEXT_MUTED,
        );
    }
    if style_resp.clicked() {
        actions.push(UiAction::ToggleStylePicker);
    }

    // 2. Version + In-App Updater strip
    match app.update_status.clone() {
        UpdateUiStatus::Available(release) => {
            let label = format!("Update v{}", release.version);
            let (btn_rect, btn_resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
            let btn_resp = btn_resp
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(format!(
                    "Download & install Resona v{} (SHA-256 verified)",
                    release.version
                ));
            if ui.is_rect_visible(btn_rect) {
                let fill = if btn_resp.hovered() {
                    palette.primary_hover
                } else {
                    palette.primary
                };
                ui.painter()
                    .rect_filled(btn_rect, CornerRadius::same(8), fill);
                let ir = Rect::from_center_size(
                    pos2(btn_rect.min.x + 18.0, btn_rect.center().y),
                    Vec2::splat(12.5),
                );
                icons::paint_icon(ui.painter(), ir, Icon::Download, palette.on_primary);
                ui.painter().text(
                    pos2(btn_rect.center().x + 6.0, btn_rect.center().y),
                    Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(11.8),
                    palette.on_primary,
                );
            }
            if btn_resp.clicked() {
                actions.push(UiAction::InstallAvailableUpdate);
            }
        }
        UpdateUiStatus::Downloading {
            version,
            progress,
            stage,
        } => {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Updating v{version}"))
                            .size(10.5)
                            .color(theme::TEXT_SECONDARY),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(stage)
                                .size(10.5)
                                .monospace()
                                .color(palette.primary_hover),
                        );
                    });
                });
                let (bar_rect, _) = ui.allocate_exact_size(vec2(w, 5.0), Sense::hover());
                ui.painter()
                    .rect_filled(bar_rect, CornerRadius::same(3), palette.border_subtle);
                let fill_w = (bar_rect.width() * progress.clamp(0.0, 1.0)).max(2.0);
                let fill_rect = Rect::from_min_size(bar_rect.min, vec2(fill_w, bar_rect.height()));
                ui.painter()
                    .rect_filled(fill_rect, CornerRadius::same(3), palette.primary);
            });
        }
        UpdateUiStatus::Applying => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Restarting Resona…")
                        .size(10.8)
                        .color(palette.primary_hover),
                );
            });
        }
        UpdateUiStatus::Checking => {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Resona v{}", updater::CURRENT_VERSION))
                        .size(10.5)
                        .color(theme::TEXT_MUTED),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spinner();
                });
            });
        }
        UpdateUiStatus::Idle | UpdateUiStatus::UpToDate => {
            let up_to_date = matches!(app.update_status, UpdateUiStatus::UpToDate);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Resona v{}", updater::CURRENT_VERSION))
                        .size(10.5)
                        .color(theme::TEXT_MUTED),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let tip = if up_to_date {
                        "Up to date — click to check again"
                    } else {
                        "Check for updates"
                    };
                    if icons::icon_button(
                        ui,
                        if up_to_date {
                            Icon::Check
                        } else {
                            Icon::Refresh
                        },
                        22.0,
                        12.0,
                        if up_to_date {
                            palette.primary
                        } else {
                            theme::TEXT_MUTED
                        },
                        theme::TEXT_PRIMARY,
                        None,
                        tip,
                    )
                    .clicked()
                    {
                        actions.push(UiAction::CheckForUpdates);
                    }
                });
            });
        }
    }
}

/// Paints a crisp circular swatch representing `style` (or live adaptive album art for `AutoAlbum`).
pub(crate) fn paint_theme_swatch(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    style: ThemeStyle,
    live_palette: &AlbumPalette,
) {
    if style == ThemeStyle::AutoAlbum {
        // Multi-hue studio ring around the live extracted album primary dot
        let ring_colors = [
            Color32::from_rgb(0xFF, 0x3B, 0x5C),
            Color32::from_rgb(0xF5, 0xA6, 0x2E),
            Color32::from_rgb(0x1E, 0xD7, 0x96),
            Color32::from_rgb(0x46, 0x7A, 0xFF),
        ];
        for (i, color) in ring_colors.iter().enumerate() {
            let angle = (i as f32) * std::f32::consts::FRAC_PI_2 - std::f32::consts::FRAC_PI_4;
            let dot_pos = pos2(
                center.x + angle.cos() * (radius * 0.55),
                center.y + angle.sin() * (radius * 0.55),
            );
            painter.circle_filled(dot_pos, radius * 0.36, *color);
        }
        painter.circle_filled(center, radius * 0.48, live_palette.primary);
        painter.circle_stroke(center, radius, Stroke::new(1.0_f32, live_palette.border_strong));
    } else {
        let (bg, accent) = style.swatch_colors();
        painter.circle_filled(center, radius, bg);
        painter.circle_stroke(
            center,
            radius,
            Stroke::new(1.1_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 65)),
        );
        painter.circle_filled(center, radius * 0.54, accent);
    }
}

fn section_caption(ui: &mut Ui, label: &str) {
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(
            RichText::new(label)
                .size(10.5)
                .strong()
                .color(theme::TEXT_MUTED),
        );
    });
}

#[allow(clippy::too_many_arguments)]
fn nav_item(
    ui: &mut Ui,
    palette: &AlbumPalette,
    icon: Icon,
    label: &str,
    active: bool,
    trailing: Option<&str>,
    h: f32,
    on_click: impl FnOnce(),
) {
    let w = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let hover_t = anim::hover_t(ui.ctx(), response.id.with("nav_h"), hovered);
        let active_t = anim::active_t(ui.ctx(), response.id.with("nav_a"), active);

        // Smooth hover fill crossfading seamlessly into active pill fill
        if hover_t > 0.01 && active_t < 0.99 {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(7),
                theme::with_alpha(
                    palette.bg_hover,
                    (hover_t * (1.0 - active_t) * 210.0).round() as u8,
                ),
            );
        }
        if active_t > 0.01 {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(7),
                theme::with_alpha(palette.primary_soft, (active_t * 255.0).round() as u8),
            );
            let pill_h = (h - 12.0) * active_t;
            let pill = Rect::from_center_size(
                pos2(rect.min.x + 1.5, rect.center().y),
                vec2(3.0, pill_h.max(2.0)),
            );
            ui.painter().rect_filled(
                pill,
                CornerRadius::same(2),
                theme::with_alpha(palette.primary, (active_t * 255.0).round() as u8),
            );
        }

        let base_icon = theme::lerp_rgba(theme::TEXT_SECONDARY, theme::TEXT_PRIMARY, hover_t);
        let icon_color = theme::lerp_rgba(base_icon, palette.primary_hover, active_t);
        let icon_rect = Rect::from_center_size(
            pos2(rect.min.x + 20.0, rect.center().y),
            Vec2::splat(14.5),
        );
        icons::paint_icon(ui.painter(), icon_rect, icon, icon_color);

        let text_color = theme::lerp_rgba(
            theme::TEXT_SECONDARY,
            theme::TEXT_PRIMARY,
            active_t.max(hover_t),
        );

        let label_clip = Rect::from_min_max(
            pos2(rect.min.x + 36.0, rect.min.y),
            pos2(
                rect.max.x - if trailing.is_some() { 44.0 } else { 8.0 },
                rect.max.y,
            ),
        );
        ui.painter()
            .with_clip_rect(label_clip.intersect(ui.clip_rect()))
            .text(
                pos2(rect.min.x + 38.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::proportional(13.0),
                text_color,
            );

        if let Some(hint) = trailing {
            ui.painter().text(
                pos2(rect.max.x - 8.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                hint,
                egui::FontId::proportional(10.0),
                theme::TEXT_MUTED,
            );
        }
    }

    if response.clicked() {
        on_click();
    }
}

fn render_account_card(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    Frame::new()
        .fill(palette.bg_surface)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(8, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(account) = app.account.clone() {
                ui.horizontal(|ui| {
                    let (avatar_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                    if let Some(url) = account.avatar_url.as_deref() {
                        app.art_cache.paint_thumbnail(
                            ui,
                            avatar_rect,
                            Some(url),
                            CornerRadius::same(15),
                            &account.name,
                        );
                    } else {
                        ui.painter().circle(
                            avatar_rect.center(),
                            15.0,
                            palette.bg_hover,
                            Stroke::new(1.0_f32, palette.border_strong),
                        );
                        let ir = Rect::from_center_size(avatar_rect.center(), Vec2::splat(14.0));
                        icons::paint_icon(ui.painter(), ir, Icon::User, theme::TEXT_SECONDARY);
                    }

                    let name_w = (ui.available_width() - 32.0).max(60.0);
                    ui.allocate_ui_with_layout(
                        vec2(name_w, 30.0),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&account.name)
                                        .size(12.2)
                                        .strong()
                                        .color(theme::TEXT_PRIMARY),
                                )
                                .truncate(),
                            );
                            if let Some(handle) = &account.handle {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(handle)
                                            .size(10.5)
                                            .color(theme::TEXT_MUTED),
                                    )
                                    .truncate(),
                                );
                            }
                        },
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icons::icon_button(
                            ui,
                            Icon::SignOut,
                            26.0,
                            13.0,
                            theme::TEXT_MUTED,
                            theme::TEXT_PRIMARY,
                            Some(palette.bg_sidebar),
                            "Sign Out",
                        )
                        .clicked()
                        {
                            actions.push(UiAction::SignOut);
                        }
                    });
                });
            } else {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        let (icon_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                        ui.painter()
                            .circle_filled(icon_rect.center(), 10.0, palette.bg_hover);
                        let ir = Rect::from_center_size(icon_rect.center(), Vec2::splat(11.0));
                        icons::paint_icon(ui.painter(), ir, Icon::User, theme::TEXT_SECONDARY);
                        ui.label(
                            RichText::new("Guest Mode")
                                .size(12.0)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                    });
                    let btn = egui::Button::new(
                        RichText::new("Sign in with Google")
                            .size(12.0)
                            .strong()
                            .color(palette.on_primary),
                    )
                    .fill(palette.primary)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(7))
                    .min_size(vec2(ui.available_width(), 26.0));
                    if ui
                        .add(btn)
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        actions.push(UiAction::OpenAuthModal);
                    }
                });
            }
        });
}

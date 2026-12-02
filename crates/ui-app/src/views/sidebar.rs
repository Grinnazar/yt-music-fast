use egui::{
    CornerRadius, CursorIcon, Frame, Margin, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
    pos2, vec2,
};

use crate::app::{NavTab, UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme::{self, AlbumPalette};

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
                .inner_margin(Margin::symmetric(12, 16)),
        )
        .show(ctx, |ui| {
            // Brand header with dynamic accent emblem
            ui.horizontal(|ui| {
                let (logo_rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                ui.painter().rect_filled(
                    logo_rect.expand(1.5),
                    CornerRadius::same(9),
                    palette.primary_alpha(45),
                );
                ui.painter()
                    .rect_filled(logo_rect, CornerRadius::same(8), palette.primary);
                let play_rect = Rect::from_center_size(
                    logo_rect.center() + vec2(1.0, 0.0),
                    Vec2::splat(13.0),
                );
                icons::paint_icon(ui.painter(), play_rect, Icon::Play, palette.on_primary);

                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(
                        RichText::new("YT Music Fast")
                            .size(14.5)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.label(
                        RichText::new("NATIVE STUDIO")
                            .size(9.5)
                            .color(theme::TEXT_MUTED),
                    );
                });
            });

            ui.add_space(16.0);
            ui.spacing_mut().item_spacing.y = 4.0;

            // Primary navigation
            section_caption(ui, "LIBRARY");
            ui.add_space(2.0);

            nav_item(
                ui,
                &palette,
                Icon::Home,
                "Discover",
                app.active_tab == NavTab::Discover,
                None,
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
                || actions.push(UiAction::Navigate(NavTab::LikedSongs)),
            );
            nav_item(
                ui,
                &palette,
                Icon::Playlist,
                "Playlists",
                app.active_tab == NavTab::Playlists,
                None,
                || actions.push(UiAction::Navigate(NavTab::Playlists)),
            );
            nav_item(
                ui,
                &palette,
                Icon::Search,
                "Search",
                app.active_tab == NavTab::Search,
                Some("Ctrl+F"),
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
                nav_item(ui, &palette, Icon::Artist, artist_label, true, None, || {});
            }

            ui.add_space(12.0);
            section_caption(ui, "NOW PLAYING");
            ui.add_space(2.0);

            let karaoke_active = app.active_tab == NavTab::Karaoke || app.show_karaoke_panel;
            nav_item(
                ui,
                &palette,
                Icon::Microphone,
                "Karaoke Lyrics",
                karaoke_active,
                Some("L"),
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
                || actions.push(UiAction::ToggleQueueDrawer),
            );

            // Anchor Google Account card cleanly to the very bottom of the sidebar rail
            let card_h_id = ui.id().with(("sidebar_account_h", app.account.is_some()));
            let prev_card_h = ui
                .ctx()
                .data_mut(|d| d.get_temp::<f32>(card_h_id))
                .unwrap_or(if app.account.is_some() { 94.0 } else { 104.0 });
            let spacer = (ui.available_height() - prev_card_h).max(12.0);
            ui.add_space(spacer);
            let actual_h = render_account_card(app, ui, &palette, actions);
            ui.ctx().data_mut(|d| d.insert_temp(card_h_id, actual_h));
            if (actual_h - prev_card_h).abs() > 0.5 {
                ui.ctx().request_repaint();
            }
        });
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

fn nav_item(
    ui: &mut Ui,
    palette: &AlbumPalette,
    icon: Icon,
    label: &str,
    active: bool,
    trailing: Option<&str>,
    on_click: impl FnOnce(),
) {
    let w = ui.available_width();
    let h = 35.0;
    let (rect, response) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let hover_t = ui
            .ctx()
            .animate_bool_with_time(response.id.with("nav_h"), hovered, 0.12);

        if active {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(8), palette.primary_soft);
            let pill = Rect::from_min_size(
                pos2(rect.min.x, rect.min.y + 8.0),
                vec2(3.0, h - 16.0),
            );
            ui.painter()
                .rect_filled(pill, CornerRadius::same(2), palette.primary);
        } else if hover_t > 0.01 {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(8),
                theme::with_alpha(palette.bg_hover, (hover_t * 210.0).round() as u8),
            );
        }

        let icon_color = if active {
            palette.primary_hover
        } else {
            theme::lerp_rgba(theme::TEXT_SECONDARY, theme::TEXT_PRIMARY, hover_t)
        };
        let icon_rect = Rect::from_center_size(
            pos2(rect.min.x + 22.0, rect.center().y),
            Vec2::splat(16.0),
        );
        icons::paint_icon(ui.painter(), icon_rect, icon, icon_color);

        let text_color = if active {
            theme::TEXT_PRIMARY
        } else {
            theme::lerp_rgba(theme::TEXT_SECONDARY, theme::TEXT_PRIMARY, hover_t)
        };

        let label_clip = Rect::from_min_max(
            pos2(rect.min.x + 40.0, rect.min.y),
            pos2(
                rect.max.x - if trailing.is_some() { 44.0 } else { 10.0 },
                rect.max.y,
            ),
        );
        ui.painter()
            .with_clip_rect(label_clip.intersect(ui.clip_rect()))
            .text(
                pos2(rect.min.x + 42.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::proportional(13.5),
                text_color,
            );

        if let Some(hint) = trailing {
            ui.painter().text(
                pos2(rect.max.x - 10.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                hint,
                egui::FontId::proportional(10.5),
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
) -> f32 {
    let resp = Frame::new()
        .fill(palette.bg_surface)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(account) = app.account.clone() {
                ui.horizontal(|ui| {
                    let (avatar_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                    if let Some(url) = account.avatar_url.as_deref() {
                        app.art_cache.paint_thumbnail(
                            ui,
                            avatar_rect,
                            Some(url),
                            CornerRadius::same(17),
                            &account.name,
                        );
                    } else {
                        ui.painter().circle(
                            avatar_rect.center(),
                            17.0,
                            palette.bg_hover,
                            Stroke::new(1.0_f32, palette.border_strong),
                        );
                        let ir = Rect::from_center_size(avatar_rect.center(), Vec2::splat(16.0));
                        icons::paint_icon(ui.painter(), ir, Icon::User, theme::TEXT_SECONDARY);
                    }

                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add(
                            egui::Label::new(
                                RichText::new(&account.name)
                                    .size(13.0)
                                    .strong()
                                    .color(theme::TEXT_PRIMARY),
                            )
                            .truncate(),
                        );
                        if let Some(handle) = &account.handle {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(handle)
                                        .size(11.0)
                                        .color(theme::TEXT_MUTED),
                                )
                                .truncate(),
                            );
                        }
                    });
                });

                ui.add_space(8.0);
                let (btn_rect, btn_resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                let btn_resp = btn_resp.on_hover_cursor(CursorIcon::PointingHand);
                if ui.is_rect_visible(btn_rect) {
                    let bg = if btn_resp.hovered() {
                        palette.bg_hover
                    } else {
                        palette.bg_sidebar
                    };
                    ui.painter().rect(
                        btn_rect,
                        CornerRadius::same(7),
                        bg,
                        Stroke::new(1.0_f32, palette.border_subtle),
                        StrokeKind::Inside,
                    );
                    let ir = Rect::from_center_size(
                        pos2(btn_rect.center().x - 32.0, btn_rect.center().y),
                        Vec2::splat(13.0),
                    );
                    icons::paint_icon(ui.painter(), ir, Icon::SignOut, theme::TEXT_SECONDARY);
                    ui.painter().text(
                        pos2(btn_rect.center().x + 8.0, btn_rect.center().y),
                        egui::Align2::CENTER_CENTER,
                        "Sign Out",
                        egui::FontId::proportional(12.0),
                        theme::TEXT_SECONDARY,
                    );
                }
                if btn_resp.clicked() {
                    actions.push(UiAction::SignOut);
                }
            } else {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        let (icon_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                        ui.painter()
                            .circle_filled(icon_rect.center(), 11.0, palette.bg_hover);
                        let ir = Rect::from_center_size(icon_rect.center(), Vec2::splat(12.0));
                        icons::paint_icon(ui.painter(), ir, Icon::User, theme::TEXT_SECONDARY);
                        ui.label(
                            RichText::new("Guest Mode")
                                .size(12.5)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                    });
                    ui.label(
                        RichText::new("Sync Likes & Playlists")
                            .size(11.0)
                            .color(theme::TEXT_MUTED),
                    );
                    ui.add_space(2.0);
                    let btn = egui::Button::new(
                        RichText::new("Sign in with Google")
                            .size(12.5)
                            .strong()
                            .color(palette.on_primary),
                    )
                    .fill(palette.primary)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(vec2(ui.available_width(), 30.0));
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
    resp.response.rect.height()
}

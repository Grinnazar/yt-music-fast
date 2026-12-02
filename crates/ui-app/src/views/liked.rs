use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, RichText, ScrollArea, Sense, Stroke,
    Ui, Vec2, vec2,
};

use crate::app::{UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme;
use crate::views;

/// Liked Songs page: guest sign-in prompt OR gradient header card + scrollable track table.
pub fn render(app: &mut YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    Frame::new()
        .inner_margin(Margin::symmetric(28, 22))
        .show(ui, |ui| {
            if app.account.is_none() {
                views::render_sign_in_prompt(
                    ui,
                    Icon::HeartFilled,
                    "Sign in to access your Liked Songs",
                    "Connect your YouTube Music account to browse, shuffle, and rate your personal Liked Songs library.",
                    actions,
                );
                return;
            }

            if let Some(err) = app.liked_error.clone() {
                views::render_error_banner(ui, &format!("Couldn't load Liked Songs: {err}"), || {
                    actions.push(UiAction::RefreshLiked);
                });
                ui.add_space(12.0);
            }

            if app.liked_loading && app.liked_songs.is_none() {
                ui.add_space(32.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Loading your Liked Songs…")
                            .size(14.0)
                            .color(theme::TEXT_SECONDARY),
                    );
                });
                return;
            }

            let detail = app.liked_songs.clone().unwrap_or_default();
            let track_count = detail.tracks.len();

            ScrollArea::vertical()
                .id_salt("liked_songs_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // Rich obsidian-crimson header card
                    Frame::new()
                        .fill(Color32::from_rgb(0x1E, 0x16, 0x1D))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x3D, 0x22, 0x2D)))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::same(22))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                // Emblem square tile
                                let (tile_rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(112.0), Sense::hover());
                                ui.painter().rect_filled(
                                    tile_rect,
                                    CornerRadius::same(12),
                                    theme::ACCENT,
                                );
                                let hr = Rect::from_center_size(tile_rect.center(), Vec2::splat(48.0));
                                icons::paint_icon(ui.painter(), hr, Icon::HeartFilled, Color32::WHITE);

                                ui.add_space(18.0);
                                ui.vertical(|ui| {
                                    theme::badge(ui, "LIBRARY PLAYLIST", true);
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new("Liked Songs")
                                            .size(28.0)
                                            .strong()
                                            .color(theme::TEXT_PRIMARY),
                                    );
                                    ui.add_space(2.0);
                                    let meta = format!(
                                        "{} {}",
                                        track_count,
                                        if track_count == 1 { "song" } else { "songs" }
                                    );
                                    ui.label(
                                        RichText::new(meta)
                                            .size(13.5)
                                            .color(theme::TEXT_SECONDARY),
                                    );
                                    ui.add_space(12.0);

                                    ui.horizontal(|ui| {
                                        if theme::accent_pill_button(ui, "Play All").clicked()
                                            && !detail.tracks.is_empty()
                                        {
                                            actions.push(UiAction::PlayTrack {
                                                track: detail.tracks[0].clone(),
                                                queue: detail.tracks.clone(),
                                                index: 0,
                                            });
                                        }
                                        if theme::pill_button(ui, "Shuffle Play", false).clicked()
                                            && !detail.tracks.is_empty()
                                        {
                                            actions.push(UiAction::ShufflePlayTracks(
                                                detail.tracks.clone(),
                                            ));
                                        }
                                        if icons::icon_button(
                                            ui,
                                            Icon::Refresh,
                                            32.0,
                                            15.0,
                                            theme::TEXT_SECONDARY,
                                            theme::TEXT_PRIMARY,
                                            Some(theme::BG_SURFACE),
                                            "Refresh Liked Songs",
                                        )
                                        .clicked()
                                        {
                                            actions.push(UiAction::RefreshLiked);
                                        }
                                    });
                                });
                            });
                        });

                    ui.add_space(18.0);

                    if detail.tracks.is_empty() {
                        ui.label(
                            RichText::new("No liked songs found yet.")
                                .size(14.0)
                                .color(theme::TEXT_MUTED),
                        );
                        return;
                    }

                    // Clean table header row
                    render_table_header(ui, true);
                    ui.add_space(6.0);

                    for (idx, track) in detail.tracks.iter().enumerate() {
                        let queue_clone = detail.tracks.clone();
                        let track_clone = track.clone();
                        views::render_track_row(
                            app,
                            ui,
                            idx,
                            track,
                            true,
                            move || UiAction::PlayTrack {
                                track: track_clone,
                                queue: queue_clone,
                                index: idx,
                            },
                            actions,
                        );
                    }

                    if detail.continuation.is_some() {
                        ui.add_space(16.0);
                        ui.vertical_centered(|ui| {
                            if app.liked_loading_more {
                                ui.spinner();
                            } else if theme::pill_button(ui, "Load more songs", false).clicked() {
                                actions.push(UiAction::LoadMoreLiked);
                            }
                        });
                        ui.add_space(16.0);
                    }
                });
        });
}

pub fn render_table_header(ui: &mut Ui, show_album: bool) {
    let avail_w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(avail_w, 24.0), Sense::hover());

    ui.painter().line_segment(
        [
            egui::pos2(rect.min.x, rect.max.y),
            egui::pos2(rect.max.x, rect.max.y),
        ],
        Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
    );

    ui.painter().text(
        egui::pos2(rect.min.x + 22.0, rect.center().y),
        egui::Align2::CENTER_CENTER,
        "#",
        egui::FontId::proportional(11.0),
        theme::TEXT_MUTED,
    );
    ui.painter().text(
        egui::pos2(rect.min.x + 94.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "TITLE",
        egui::FontId::proportional(11.0),
        theme::TEXT_MUTED,
    );

    let right_cluster_w = 186.0;
    if show_album && avail_w > 640.0 {
        let album_w = (avail_w * 0.24).clamp(120.0, 220.0);
        let album_x = (rect.max.x - right_cluster_w - album_w - 2.0).max(rect.min.x + 240.0);
        ui.painter().text(
            egui::pos2(album_x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            "ALBUM",
            egui::FontId::proportional(11.0),
            theme::TEXT_MUTED,
        );
    }

    ui.painter().text(
        egui::pos2(rect.max.x - 14.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        "TIME",
        egui::FontId::proportional(11.0),
        theme::TEXT_MUTED,
    );
    let _ = Align::Center;
    let _ = Layout::default();
}

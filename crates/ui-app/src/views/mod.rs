pub mod auth_modal;
pub mod home;
pub mod liked;
pub mod lyrics;
pub mod player_bar;
pub mod playlists;
pub mod queue;
pub mod search;
pub mod sidebar;

use egui::{
    Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};
use ytm_core::{LikeStatus, PlaylistSummary, Track};

use crate::app::{NavTab, UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme;

/// Shared square album/playlist media card (164px wide, rounded 10px art, hover play badge).
pub fn render_track_card(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    track: &Track,
    actions: &mut Vec<UiAction>,
) {
    let card_w = 166.0;
    let art_size = 146.0;
    let is_current = app
        .snapshot
        .current_track
        .as_ref()
        .is_some_and(|c| c.video_id == track.video_id);

    let (rect, response) = ui.allocate_exact_size(vec2(card_w, 224.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let fill = if hovered {
            theme::BG_ELEVATED
        } else {
            theme::BG_SURFACE
        };
        let border = if is_current {
            theme::ACCENT
        } else if hovered {
            theme::BORDER_STRONG
        } else {
            theme::BORDER_SUBTLE
        };

        ui.painter().rect(
            rect,
            CornerRadius::same(theme::CARD_RADIUS),
            fill,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );

        // Cover art
        let art_rect = Rect::from_min_size(rect.min + vec2(10.0, 10.0), Vec2::splat(art_size));
        app.art_cache.paint_thumbnail(
            ui,
            art_rect,
            track.thumbnail_url.as_deref(),
            CornerRadius::same(8),
            &track.video_id,
        );

        // Hover / active play badge in bottom-right of cover art
        if hovered || is_current {
            let badge_center = pos2(art_rect.max.x - 22.0, art_rect.max.y - 22.0);
            ui.painter().circle_filled(
                badge_center,
                16.0,
                if hovered {
                    theme::ACCENT_HOVER
                } else {
                    theme::ACCENT
                },
            );
            let icon_rect = Rect::from_center_size(badge_center + vec2(1.0, 0.0), Vec2::splat(13.0));
            icons::paint_icon(ui.painter(), icon_rect, Icon::Play, Color32::WHITE);
        }

        // Title & artist lines clipped inside card bounds without perturbing parent horizontal layout
        let text_rect = Rect::from_min_max(
            pos2(rect.min.x + 10.0, art_rect.max.y + 10.0),
            pos2(rect.max.x - 10.0, rect.max.y - 8.0),
        );
        let mut text_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(text_rect)
                .layout(Layout::top_down(Align::LEFT)),
        );
        text_ui.set_clip_rect(text_rect.intersect(ui.clip_rect()));
        text_ui.spacing_mut().item_spacing.y = 3.0;
        text_ui.add(
            egui::Label::new(
                RichText::new(&track.title)
                    .size(13.5)
                    .strong()
                    .color(if is_current {
                        theme::ACCENT_HOVER
                    } else {
                        theme::TEXT_PRIMARY
                    }),
            )
            .truncate(),
        );
        text_ui.add(
            egui::Label::new(
                RichText::new(track.artists_display())
                    .size(12.0)
                    .color(theme::TEXT_SECONDARY),
            )
            .truncate(),
        );
    }

    if response.clicked() {
        actions.push(UiAction::PlayTrackWithRadio(track.clone()));
    }

    response.context_menu(|ui| {
        if ui.button("Play now").clicked() {
            actions.push(UiAction::PlayTrackWithRadio(track.clone()));
            ui.close();
        }
        if ui.button("Play next").clicked() {
            actions.push(UiAction::PlayNext(track.clone()));
            ui.close();
        }
        if ui.button("Add to Up Next queue").clicked() {
            actions.push(UiAction::Enqueue(track.clone()));
            ui.close();
        }
    });
}

/// Shared square playlist/album card with rounded 10px cover art and hover play emblem.
pub fn render_playlist_card(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    playlist: &PlaylistSummary,
    return_to: NavTab,
    actions: &mut Vec<UiAction>,
) {
    let card_w = 166.0;
    let art_size = 146.0;
    let (rect, response) = ui.allocate_exact_size(vec2(card_w, 228.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let fill = if hovered {
            theme::BG_ELEVATED
        } else {
            theme::BG_SURFACE
        };
        let border = if hovered {
            theme::BORDER_STRONG
        } else {
            theme::BORDER_SUBTLE
        };

        ui.painter().rect(
            rect,
            CornerRadius::same(theme::CARD_RADIUS),
            fill,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );

        let art_rect = Rect::from_min_size(rect.min + vec2(10.0, 10.0), Vec2::splat(art_size));
        app.art_cache.paint_thumbnail(
            ui,
            art_rect,
            playlist.thumbnail_url.as_deref(),
            CornerRadius::same(8),
            &playlist.browse_id,
        );

        if hovered {
            let badge_center = pos2(art_rect.max.x - 22.0, art_rect.max.y - 22.0);
            ui.painter()
                .circle_filled(badge_center, 16.0, theme::ACCENT);
            let icon_rect =
                Rect::from_center_size(badge_center + vec2(1.0, 0.0), Vec2::splat(13.0));
            icons::paint_icon(ui.painter(), icon_rect, Icon::Play, Color32::WHITE);
        }

        let text_rect = Rect::from_min_max(
            pos2(rect.min.x + 10.0, art_rect.max.y + 10.0),
            pos2(rect.max.x - 10.0, rect.max.y - 8.0),
        );
        let mut text_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(text_rect)
                .layout(Layout::top_down(Align::LEFT)),
        );
        text_ui.set_clip_rect(text_rect.intersect(ui.clip_rect()));
        text_ui.spacing_mut().item_spacing.y = 3.0;
        text_ui.add(
            egui::Label::new(
                RichText::new(&playlist.title)
                    .size(13.5)
                    .strong()
                    .color(theme::TEXT_PRIMARY),
            )
            .truncate(),
        );
        let sub = if !playlist.subtitle.is_empty() {
            playlist.subtitle.clone()
        } else {
            playlist.track_count.clone().unwrap_or_default()
        };
        text_ui.add(
            egui::Label::new(
                RichText::new(sub)
                    .size(12.0)
                    .color(theme::TEXT_SECONDARY),
            )
            .truncate(),
        );
    }

    if response.clicked() {
        actions.push(UiAction::OpenPlaylist {
            summary: playlist.clone(),
            return_to,
        });
    }
}

/// Shared scrollable track list row with index, mini artwork, title/artist, album, duration,
/// and instant Like / Dislike / Play Next / Enqueue actions.
#[allow(clippy::too_many_arguments)]
pub fn render_track_row(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    index: usize,
    track: &Track,
    show_album: bool,
    on_play: impl FnOnce() -> UiAction,
    actions: &mut Vec<UiAction>,
) {
    let is_current = app
        .snapshot
        .current_track
        .as_ref()
        .is_some_and(|c| c.video_id == track.video_id);
    let row_height = 54.0;
    let avail_w = ui.available_width();

    let (row_rect, row_resp) = ui.allocate_exact_size(vec2(avail_w, row_height), Sense::click());
    let hovered = ui.rect_contains_pointer(row_rect);

    if ui.is_rect_visible(row_rect) {
        let bg = if is_current {
            Color32::from_rgba_unmultiplied(0xFF, 0x3B, 0x5C, 22)
        } else if hovered {
            theme::BG_SURFACE
        } else {
            Color32::TRANSPARENT
        };
        if bg != Color32::TRANSPARENT {
            ui.painter()
                .rect_filled(row_rect, CornerRadius::same(8), bg);
        }
        if is_current {
            let bar = Rect::from_min_size(
                pos2(row_rect.min.x, row_rect.min.y + 10.0),
                vec2(3.0, row_height - 20.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(2), theme::ACCENT);
        }

        // Track index / hover play icon
        let idx_rect = Rect::from_min_size(pos2(row_rect.min.x + 8.0, row_rect.min.y), vec2(28.0, row_height));
        if hovered || is_current {
            let icon_rect = Rect::from_center_size(idx_rect.center(), Vec2::splat(13.0));
            icons::paint_icon(
                ui.painter(),
                icon_rect,
                Icon::Play,
                if is_current {
                    theme::ACCENT
                } else {
                    theme::TEXT_PRIMARY
                },
            );
        } else {
            ui.painter().text(
                idx_rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("{}", index + 1),
                egui::FontId::proportional(12.5),
                theme::TEXT_MUTED,
            );
        }

        // 40x40 rounded mini artwork
        let art_rect = Rect::from_min_size(
            pos2(row_rect.min.x + 42.0, row_rect.min.y + 7.0),
            Vec2::splat(40.0),
        );
        app.art_cache.paint_thumbnail(
            ui,
            art_rect,
            track.thumbnail_url.as_deref(),
            CornerRadius::same(6),
            &track.video_id,
        );

        // Right-aligned action cluster + duration
        let right_cluster_w = 186.0;
        let album_w = if show_album && avail_w > 640.0 {
            (avail_w * 0.24).clamp(120.0, 220.0)
        } else {
            0.0
        };
        let title_left = art_rect.max.x + 12.0;
        let title_right = (row_rect.max.x - right_cluster_w - album_w - 12.0).max(title_left + 80.0);

        let title_rect = Rect::from_min_max(
            pos2(title_left, row_rect.min.y + 7.0),
            pos2(title_right, row_rect.max.y - 7.0),
        );
        let mut title_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(title_rect)
                .layout(Layout::top_down(Align::LEFT)),
        );
        title_ui.set_clip_rect(title_rect.intersect(ui.clip_rect()));
        title_ui.spacing_mut().item_spacing.y = 2.0;
        title_ui.add(
            egui::Label::new(
                RichText::new(&track.title)
                    .size(13.5)
                    .strong()
                    .color(if is_current {
                        theme::ACCENT_HOVER
                    } else {
                        theme::TEXT_PRIMARY
                    }),
            )
            .truncate(),
        );
        title_ui.add(
            egui::Label::new(
                RichText::new(track.artists_display())
                    .size(12.0)
                    .color(theme::TEXT_SECONDARY),
            )
            .truncate(),
        );

        // Optional album column
        if album_w > 0.0 {
            let album_rect = Rect::from_min_max(
                pos2(title_right + 10.0, row_rect.min.y),
                pos2(title_right + 10.0 + album_w - 10.0, row_rect.max.y),
            );
            let mut album_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(album_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            album_ui.set_clip_rect(album_rect.intersect(ui.clip_rect()));
            album_ui.add(
                egui::Label::new(
                    RichText::new(track.album.as_deref().unwrap_or(""))
                        .size(12.5)
                        .color(theme::TEXT_MUTED),
                )
                .truncate(),
            );
        }

        // Right-side controls (Play Next, Add to Queue, Like, Dislike, Duration)
        let actions_rect = Rect::from_min_max(
            pos2(row_rect.max.x - right_cluster_w, row_rect.min.y),
            pos2(row_rect.max.x - 10.0, row_rect.max.y),
        );
        let mut clicked_sub_button = false;
        let mut actions_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(actions_rect)
                .layout(Layout::right_to_left(Align::Center)),
        );
        actions_ui.spacing_mut().item_spacing.x = 4.0;
        {
            let ui = &mut actions_ui;
            // Duration
            ui.allocate_ui_with_layout(
                vec2(44.0, row_height),
                Layout::right_to_left(Align::Center),
                |ui| {
                    ui.label(
                        RichText::new(track.duration_display())
                            .size(12.0)
                            .monospace()
                            .color(theme::TEXT_MUTED),
                    );
                },
            );

            // Dislike
            let disliked = track.like_status == LikeStatus::Disliked;
            let dislike_color = if disliked {
                theme::ACCENT
            } else if hovered {
                theme::TEXT_SECONDARY
            } else {
                theme::TEXT_MUTED
            };
            if icons::icon_button(
                ui,
                if disliked {
                    Icon::ThumbsDownFilled
                } else {
                    Icon::ThumbsDown
                },
                26.0,
                14.0,
                dislike_color,
                theme::TEXT_PRIMARY,
                None,
                "Dislike",
            )
            .clicked()
            {
                clicked_sub_button = true;
                actions.push(UiAction::RateTrack {
                    video_id: track.video_id.clone(),
                    target: LikeStatus::Disliked,
                });
            }

            // Like
            let liked = track.like_status == LikeStatus::Liked;
            let like_color = if liked {
                theme::ACCENT
            } else if hovered {
                theme::TEXT_SECONDARY
            } else {
                theme::TEXT_MUTED
            };
            if icons::icon_button(
                ui,
                if liked {
                    Icon::ThumbsUpFilled
                } else {
                    Icon::ThumbsUp
                },
                26.0,
                14.0,
                like_color,
                theme::ACCENT_HOVER,
                None,
                "Like",
            )
            .clicked()
            {
                clicked_sub_button = true;
                actions.push(UiAction::RateTrack {
                    video_id: track.video_id.clone(),
                    target: LikeStatus::Liked,
                });
            }

            // Queue micro buttons visible on hover
            if hovered {
                if icons::icon_button(
                    ui,
                    Icon::Plus,
                    26.0,
                    13.0,
                    theme::TEXT_SECONDARY,
                    theme::TEXT_PRIMARY,
                    None,
                    "Add to Up Next",
                )
                .clicked()
                {
                    clicked_sub_button = true;
                    actions.push(UiAction::Enqueue(track.clone()));
                }
                if icons::icon_button(
                    ui,
                    Icon::PlayNext,
                    26.0,
                    13.0,
                    theme::TEXT_SECONDARY,
                    theme::TEXT_PRIMARY,
                    None,
                    "Play next",
                )
                .clicked()
                {
                    clicked_sub_button = true;
                    actions.push(UiAction::PlayNext(track.clone()));
                }
            }
        }

        if row_resp.clicked() && !clicked_sub_button {
            actions.push(on_play());
        }
    }
}

/// Tasteful guest sign-in prompt card used on Liked Songs and Playlists pages.
pub fn render_sign_in_prompt(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    description: &str,
    actions: &mut Vec<UiAction>,
) {
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        Frame::new()
            .fill(theme::BG_SURFACE)
            .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::symmetric(36, 32))
            .show(ui, |ui| {
                ui.set_max_width(420.0);
                ui.vertical_centered(|ui| {
                    let (emblem_rect, _) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
                    ui.painter().circle_filled(emblem_rect.center(), 28.0, theme::ACCENT_SOFT);
                    let icon_rect = Rect::from_center_size(emblem_rect.center(), Vec2::splat(26.0));
                    icons::paint_icon(ui.painter(), icon_rect, icon, theme::ACCENT);

                    ui.add_space(16.0);
                    ui.label(
                        RichText::new(title)
                            .size(19.0)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(description)
                            .size(13.5)
                            .color(theme::TEXT_SECONDARY),
                    );
                    ui.add_space(20.0);
                    if theme::accent_pill_button(ui, "Sign in with Google").clicked() {
                        actions.push(UiAction::OpenAuthModal);
                    }
                });
            });
    });
}

/// Tasteful inline error card with a retry button.
pub fn render_error_banner(ui: &mut Ui, message: &str, on_retry: impl FnOnce()) {
    Frame::new()
        .fill(Color32::from_rgb(0x26, 0x16, 0x1A))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x5C, 0x26, 0x30)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(message).size(13.0).color(theme::TEXT_PRIMARY));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::pill_button(ui, "Retry", false).clicked() {
                        on_retry();
                    }
                });
            });
        });
}

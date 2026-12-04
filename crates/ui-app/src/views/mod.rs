pub mod artist;
pub mod auth_modal;
pub mod home;
pub mod liked;
pub mod lyrics;
pub mod player_bar;
pub mod playlists;
pub mod queue;
pub mod search;
pub mod settings;
pub mod sidebar;

use egui::{
    Align, Color32, CornerRadius, CursorIcon, FontId, Frame, Layout, Margin, Rect, RichText,
    Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use ytm_core::{ArtistRef, ArtistSummary, LikeStatus, PlaybackStatus, PlaylistSummary, Track};

use crate::anim;
use crate::app::{NavTab, UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme::{self, AlbumPalette};

/// Browser-style circular Back (`<`) & Forward (`>`) history buttons for page headers.
pub fn render_nav_history_buttons(app: &YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    let palette = app.palette();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let can_back = app.can_go_back();
        ui.add_enabled_ui(can_back, |ui| {
            if icons::icon_button(
                ui,
                Icon::Back,
                30.0,
                14.0,
                if can_back {
                    theme::TEXT_PRIMARY
                } else {
                    theme::TEXT_SECONDARY
                },
                palette.primary_hover,
                Some(palette.bg_surface),
                "Back (Alt+Left)",
            )
            .clicked()
            {
                actions.push(UiAction::NavBack);
            }
        });

        let can_fwd = app.can_go_forward();
        ui.add_enabled_ui(can_fwd, |ui| {
            if icons::icon_button(
                ui,
                Icon::Forward,
                30.0,
                14.0,
                if can_fwd {
                    theme::TEXT_PRIMARY
                } else {
                    theme::TEXT_SECONDARY
                },
                palette.primary_hover,
                Some(palette.bg_surface),
                "Forward (Alt+Right)",
            )
            .clicked()
            {
                actions.push(UiAction::NavForward);
            }
        });
    });
}

/// Renders a comma-separated line of clickable artist links with pointer cursor and accent underline on hover.
/// Returns `true` if any artist link was clicked (so parent row/card handlers can skip Play).
pub fn clickable_artists_line(
    ui: &mut Ui,
    palette: &AlbumPalette,
    artists: &[ArtistRef],
    font_size: f32,
    base_color: Color32,
    actions: &mut Vec<UiAction>,
) -> bool {
    if artists.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new("Unknown Artist")
                    .size(font_size)
                    .color(base_color),
            )
            .truncate(),
        );
        return false;
    }

    let mut clicked_any = false;
    let max_w = ui.available_width().max(24.0);
    let font_id = FontId::proportional(font_size);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut remaining_w = max_w;

        for (idx, artist) in artists.iter().enumerate() {
            if remaining_w <= 12.0 {
                break;
            }
            if idx > 0 {
                let sep_galley =
                    ui.painter()
                        .layout_no_wrap(", ".to_owned(), font_id.clone(), base_color);
                let sep_w = sep_galley.size().x;
                if remaining_w <= sep_w + 14.0 {
                    break;
                }
                let (sep_rect, _) = ui.allocate_exact_size(sep_galley.size(), Sense::hover());
                ui.painter().galley(sep_rect.min, sep_galley, base_color);
                remaining_w -= sep_w;
            }

            let raw_name = artist.name.trim();
            if raw_name.is_empty() {
                continue;
            }

            // Measure and truncate smoothly if this artist exceeds remaining width.
            let mut label_text = raw_name.to_owned();
            let full_galley =
                ui.painter()
                    .layout_no_wrap(label_text.clone(), font_id.clone(), base_color);
            let measured_w = full_galley.size().x;
            let text_h = full_galley.size().y;

            let draw_galley = if measured_w <= remaining_w {
                full_galley
            } else {
                // Binary-friendly char truncation with ellipsis
                let chars: Vec<char> = raw_name.chars().collect();
                let mut fit = chars.len();
                while fit > 1 {
                    fit -= 1;
                    let candidate: String = chars[..fit].iter().collect::<String>() + "…";
                    let g = ui
                        .painter()
                        .layout_no_wrap(candidate.clone(), font_id.clone(), base_color);
                    if g.size().x <= remaining_w {
                        label_text = candidate;
                        break;
                    }
                }
                ui.painter()
                    .layout_no_wrap(label_text, font_id.clone(), base_color)
            };

            let alloc_size = vec2(draw_galley.size().x.min(remaining_w), text_h);
            let (rect, resp) = ui.allocate_exact_size(alloc_size, Sense::click());
            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
            let hovered = resp.hovered();

            if ui.is_rect_visible(rect) {
                let hover_t = anim::hover_t_with_duration(
                    ui.ctx(),
                    resp.id.with("artist_link_h"),
                    hovered,
                    0.10,
                );
                let color = if hover_t > 0.01 {
                    theme::lerp_rgba(base_color, palette.primary_hover, hover_t)
                } else {
                    base_color
                };
                ui.painter()
                    .galley_with_override_text_color(rect.min, draw_galley, color);
                if hover_t > 0.02 {
                    let y = rect.max.y - 1.0;
                    ui.painter().line_segment(
                        [pos2(rect.min.x, y), pos2(rect.max.x, y)],
                        Stroke::new(
                            1.0_f32,
                            theme::with_alpha(palette.primary_hover, (hover_t * 255.0).round() as u8),
                        ),
                    );
                }
            }

            if resp.clicked() {
                clicked_any = true;
                actions.push(UiAction::OpenArtist {
                    name: raw_name.to_owned(),
                    browse_id: artist.browse_id.clone(),
                });
            }

            remaining_w -= alloc_size.x;
        }
    });

    clicked_any
}

/// Shared right-click context menu for any Track card, row, or queue item.
pub fn render_track_context_menu(ui: &mut Ui, track: &Track, actions: &mut Vec<UiAction>) {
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

    let links = track.artist_links();
    if !links.is_empty() {
        ui.separator();
        for artist in links {
            let label = format!("Go to artist: {}", artist.name);
            if ui.button(label).clicked() {
                actions.push(UiAction::OpenArtist {
                    name: artist.name,
                    browse_id: artist.browse_id,
                });
                ui.close();
            }
        }
    }
}

/// Shared square album/track media card with per-card album-color hover lift, play/eq badge,
/// clickable artist link, and right-click context menu.
pub fn render_track_card(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    track: &Track,
    actions: &mut Vec<UiAction>,
) {
    let card_w = 168.0;
    let art_size = 148.0;
    let is_current = app
        .snapshot
        .current_track
        .as_ref()
        .is_some_and(|c| c.video_id == track.video_id);
    let is_playing = is_current && matches!(app.snapshot.status, PlaybackStatus::Playing);
    let global_pal = app.palette();

    let (rect, response) = ui.allocate_exact_size(vec2(card_w, 228.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let mut artist_clicked = false;

    if ui.is_rect_visible(rect) {
        let hovered = ui.rect_contains_pointer(rect);
        let hover_t =
            anim::hover_t_with_duration(ui.ctx(), response.id.with("card_hover"), hovered, 0.14);

        // Paint artwork first so its per-card palette is cached immediately
        let art_rect = Rect::from_min_size(rect.min + vec2(10.0, 10.0), Vec2::splat(art_size));
        let card_pal = track
            .thumbnail_url
            .as_deref()
            .and_then(|u| app.art_cache.palette(u))
            .unwrap_or(global_pal);

        let fill = theme::blend_rgb(global_pal.bg_surface, card_pal.bg_hover, hover_t);
        let border = if is_current {
            card_pal.primary
        } else if hover_t > 0.01 {
            theme::blend_rgb(global_pal.border_subtle, card_pal.primary, hover_t * 0.85)
        } else {
            global_pal.border_subtle
        };
        let border_w = if is_current { 1.4 } else { 1.0 + hover_t * 0.35 };

        ui.painter().rect(
            rect,
            CornerRadius::same(theme::CARD_RADIUS),
            fill,
            Stroke::new(border_w, border),
            StrokeKind::Inside,
        );

        // Subtle per-card top tint on hover
        if hover_t > 0.02 || is_current {
            let glow_a = ((if is_current { 22.0 } else { 0.0 }) + hover_t * 28.0).round() as u8;
            theme::paint_radial_glow(
                ui.painter(),
                rect,
                pos2(rect.center().x, rect.min.y + 42.0),
                card_w * 0.72,
                92.0,
                card_pal.primary_alpha(glow_a),
                Color32::TRANSPARENT,
            );
        }

        app.art_cache.paint_thumbnail(
            ui,
            art_rect,
            track.thumbnail_url.as_deref(),
            CornerRadius::same(8),
            &track.video_id,
        );

        // Smooth Play / focus-gated equalizer badge in bottom-right of cover art
        let badge_t = if is_current { 1.0 } else { hover_t };
        if badge_t > 0.02 {
            let radius = 16.0 * (0.86 + 0.14 * badge_t);
            let slide_y = (1.0 - badge_t) * 4.0;
            let badge_center = pos2(art_rect.max.x - 22.0, art_rect.max.y - 22.0 + slide_y);
            let alpha = (badge_t * 255.0).round() as u8;

            // Soft drop shadow
            ui.painter().circle_filled(
                badge_center + vec2(0.0, 2.0),
                radius + 2.0,
                Color32::from_black_alpha((badge_t * 105.0).round() as u8),
            );
            let badge_fill = theme::with_alpha(
                theme::blend_rgb(card_pal.primary, card_pal.primary_hover, hover_t),
                alpha,
            );
            ui.painter().circle_filled(badge_center, radius, badge_fill);

            if is_current {
                let eq_alpha = ((1.0 - hover_t) * 255.0).round() as u8;
                if eq_alpha > 4 {
                    let eq_rect = Rect::from_center_size(badge_center, Vec2::splat(13.0));
                    anim::paint_playing_eq(
                        ui,
                        eq_rect,
                        theme::with_alpha(card_pal.on_primary, eq_alpha),
                        is_playing,
                        ("card_eq", &track.video_id),
                    );
                }
                let icon_alpha = (hover_t * 255.0).round() as u8;
                if icon_alpha > 4 {
                    let icon = if is_playing { Icon::Pause } else { Icon::Play };
                    let offset = if matches!(icon, Icon::Play) { 1.0 } else { 0.0 };
                    let icon_rect = Rect::from_center_size(
                        badge_center + vec2(offset, 0.0),
                        Vec2::splat(13.0),
                    );
                    icons::paint_icon(
                        ui.painter(),
                        icon_rect,
                        icon,
                        theme::with_alpha(card_pal.on_primary, icon_alpha),
                    );
                }
            } else {
                let icon_rect = Rect::from_center_size(
                    badge_center + vec2(1.0, 0.0),
                    Vec2::splat(13.0 * (0.88 + 0.12 * badge_t)),
                );
                icons::paint_icon(
                    ui.painter(),
                    icon_rect,
                    Icon::Play,
                    theme::with_alpha(card_pal.on_primary, alpha),
                );
            }
        }

        // Title & clickable artist links clipped inside card bounds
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
                        card_pal.primary_hover
                    } else {
                        theme::TEXT_PRIMARY
                    }),
            )
            .truncate(),
        );
        let links = track.artist_links();
        artist_clicked = clickable_artists_line(
            &mut text_ui,
            &card_pal,
            &links,
            12.0,
            theme::TEXT_SECONDARY,
            actions,
        );
    }

    if response.clicked() && !artist_clicked {
        if is_current {
            actions.push(UiAction::TogglePlayPause);
        } else {
            actions.push(UiAction::PlayTrackWithRadio(track.clone()));
        }
    }

    response.context_menu(|ui| render_track_context_menu(ui, track, actions));
}

/// Shared square playlist/album card with per-card album-color hover lift and animated play badge.
pub fn render_playlist_card(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    playlist: &PlaylistSummary,
    return_to: NavTab,
    actions: &mut Vec<UiAction>,
) {
    let card_w = 168.0;
    let art_size = 148.0;
    let global_pal = app.palette();
    let (rect, response) = ui.allocate_exact_size(vec2(card_w, 232.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let hovered = ui.rect_contains_pointer(rect);
        let hover_t =
            anim::hover_t_with_duration(ui.ctx(), response.id.with("pl_hover"), hovered, 0.14);

        let card_pal = playlist
            .thumbnail_url
            .as_deref()
            .and_then(|u| app.art_cache.palette(u))
            .unwrap_or(global_pal);

        let fill = theme::blend_rgb(global_pal.bg_surface, card_pal.bg_hover, hover_t);
        let border = if hover_t > 0.01 {
            theme::blend_rgb(global_pal.border_subtle, card_pal.primary, hover_t * 0.85)
        } else {
            global_pal.border_subtle
        };

        ui.painter().rect(
            rect,
            CornerRadius::same(theme::CARD_RADIUS),
            fill,
            Stroke::new(1.0 + hover_t * 0.35, border),
            StrokeKind::Inside,
        );

        if hover_t > 0.02 {
            theme::paint_radial_glow(
                ui.painter(),
                rect,
                pos2(rect.center().x, rect.min.y + 42.0),
                card_w * 0.72,
                92.0,
                card_pal.primary_alpha((hover_t * 30.0).round() as u8),
                Color32::TRANSPARENT,
            );
        }

        let art_rect = Rect::from_min_size(rect.min + vec2(10.0, 10.0), Vec2::splat(art_size));
        app.art_cache.paint_thumbnail(
            ui,
            art_rect,
            playlist.thumbnail_url.as_deref(),
            CornerRadius::same(8),
            &playlist.browse_id,
        );

        if hover_t > 0.02 {
            let radius = 16.0 * (0.86 + 0.14 * hover_t);
            let slide_y = (1.0 - hover_t) * 4.0;
            let badge_center = pos2(art_rect.max.x - 22.0, art_rect.max.y - 22.0 + slide_y);
            let alpha = (hover_t * 255.0).round() as u8;
            ui.painter().circle_filled(
                badge_center + vec2(0.0, 2.0),
                radius + 2.0,
                Color32::from_black_alpha((hover_t * 105.0).round() as u8),
            );
            ui.painter().circle_filled(
                badge_center,
                radius,
                theme::with_alpha(card_pal.primary, alpha),
            );
            let icon_rect = Rect::from_center_size(
                badge_center + vec2(1.0, 0.0),
                Vec2::splat(13.0 * (0.88 + 0.12 * hover_t)),
            );
            icons::paint_icon(
                ui.painter(),
                icon_rect,
                Icon::Play,
                theme::with_alpha(card_pal.on_primary, alpha),
            );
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

/// Circular avatar Artist card with per-artist dominant-color hover ring (Search & Related Artists).
pub fn render_artist_card(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    artist: &ArtistSummary,
    actions: &mut Vec<UiAction>,
) {
    let card_w = 166.0;
    let card_h = 220.0;
    let avatar_size = 130.0;
    let global_pal = app.palette();

    let (rect, response) = ui.allocate_exact_size(vec2(card_w, card_h), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let hover_t =
            anim::hover_t_with_duration(ui.ctx(), response.id.with("art_hover"), hovered, 0.14);

        let card_pal = artist
            .thumbnail_url
            .as_deref()
            .and_then(|u| app.art_cache.palette(u))
            .unwrap_or(global_pal);

        let fill = theme::blend_rgb(global_pal.bg_surface, card_pal.bg_hover, hover_t);
        let border = theme::blend_rgb(global_pal.border_subtle, card_pal.primary, hover_t * 0.85);

        ui.painter().rect(
            rect,
            CornerRadius::same(theme::CARD_RADIUS + 2),
            fill,
            Stroke::new(1.0 + hover_t * 0.4, border),
            StrokeKind::Inside,
        );

        if hover_t > 0.02 {
            theme::paint_radial_glow(
                ui.painter(),
                rect,
                pos2(rect.center().x, rect.min.y + 78.0),
                avatar_size * 0.78,
                avatar_size * 0.78,
                card_pal.primary_alpha((hover_t * 42.0).round() as u8),
                Color32::TRANSPARENT,
            );
        }

        let avatar_rect = Rect::from_center_size(
            pos2(rect.center().x, rect.min.y + 14.0 + avatar_size * 0.5),
            Vec2::splat(avatar_size),
        );

        // Circular avatar with dominant-color hover ring
        let ring_color = theme::blend_rgb(global_pal.border_strong, card_pal.primary, 0.35 + hover_t * 0.65);
        ui.painter().circle_stroke(
            avatar_rect.center(),
            avatar_size * 0.5 + 1.5,
            Stroke::new(1.5 + hover_t * 1.1, ring_color),
        );

        if let Some(url) = artist.thumbnail_url.as_deref() {
            app.art_cache.paint_thumbnail(
                ui,
                avatar_rect,
                Some(url),
                CornerRadius::same((avatar_size * 0.5) as u8),
                &artist.browse_id,
            );
        } else {
            icons::paint_artist_placeholder(ui.painter(), avatar_rect, &card_pal, &artist.name);
        }

        // Centered Artist Name + Subtitle
        let text_rect = Rect::from_min_max(
            pos2(rect.min.x + 10.0, avatar_rect.max.y + 12.0),
            pos2(rect.max.x - 10.0, rect.max.y - 8.0),
        );
        let mut text_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(text_rect)
                .layout(Layout::top_down(Align::Center)),
        );
        text_ui.set_clip_rect(text_rect.intersect(ui.clip_rect()));
        text_ui.spacing_mut().item_spacing.y = 2.0;
        text_ui.add(
            egui::Label::new(
                RichText::new(&artist.name)
                    .size(13.5)
                    .strong()
                    .color(theme::lerp_rgba(
                        theme::TEXT_PRIMARY,
                        card_pal.primary_hover,
                        hover_t,
                    )),
            )
            .truncate(),
        );
        let sub = if artist.subtitle.is_empty() {
            "Artist"
        } else {
            artist.subtitle.as_str()
        };
        text_ui.add(
            egui::Label::new(RichText::new(sub).size(11.5).color(theme::TEXT_MUTED)).truncate(),
        );
    }

    if response.clicked() {
        actions.push(UiAction::OpenArtist {
            name: artist.name.clone(),
            browse_id: if artist.browse_id.is_empty() {
                None
            } else {
                Some(artist.browse_id.clone())
            },
        });
    }
}

/// Shared scrollable track list row with index / animated equalizer, mini artwork, title,
/// clickable artists, optional album column, duration, hover quick-actions, and context menu.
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
    let is_playing = is_current && matches!(app.snapshot.status, PlaybackStatus::Playing);
    let palette = app.palette();
    let row_height = 54.0;
    let avail_w = ui.available_width();

    let (row_rect, row_resp) = ui.allocate_exact_size(vec2(avail_w, row_height), Sense::click());
    let hovered = ui.rect_contains_pointer(row_rect);

    let mut clicked_sub_button = false;

    if ui.is_rect_visible(row_rect) {
        let hover_t = anim::hover_t(ui.ctx(), row_resp.id.with("row_hover"), hovered);
        let active_t = anim::active_t(ui.ctx(), row_resp.id.with("row_active"), is_current);

        if hover_t > 0.01 && active_t < 0.99 {
            ui.painter().rect_filled(
                row_rect,
                CornerRadius::same(8),
                theme::with_alpha(
                    palette.bg_surface,
                    (hover_t * (1.0 - active_t) * 235.0).round() as u8,
                ),
            );
        }
        if active_t > 0.01 {
            let active_bg = palette.primary_alpha(((24.0 + hover_t * 14.0) * active_t).round() as u8);
            ui.painter()
                .rect_filled(row_rect, CornerRadius::same(8), active_bg);
            let bar_h = (row_height - 20.0) * active_t;
            let bar = Rect::from_center_size(
                pos2(row_rect.min.x + 1.5, row_rect.center().y),
                vec2(3.0, bar_h.max(2.0)),
            );
            ui.painter().rect_filled(
                bar,
                CornerRadius::same(2),
                theme::with_alpha(palette.primary, (active_t * 255.0).round() as u8),
            );
        }

        // Left column: smooth crossfade between index / focus-gated equalizer and hover Play/Pause
        let idx_rect = Rect::from_min_size(
            pos2(row_rect.min.x + 8.0, row_rect.min.y),
            vec2(28.0, row_height),
        );
        let rest_alpha = ((1.0 - hover_t) * 255.0).round() as u8;
        if rest_alpha > 4 {
            if is_current {
                let eq_rect = Rect::from_center_size(idx_rect.center(), vec2(14.0, 14.0));
                anim::paint_playing_eq(
                    ui,
                    eq_rect,
                    theme::with_alpha(palette.primary, rest_alpha),
                    is_playing,
                    ("row_eq", index, &track.video_id),
                );
            } else {
                ui.painter().text(
                    idx_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{}", index + 1),
                    egui::FontId::proportional(12.5),
                    theme::with_alpha(theme::TEXT_MUTED, rest_alpha),
                );
            }
        }
        let hover_icon_alpha = (hover_t * 255.0).round() as u8;
        if hover_icon_alpha > 4 {
            let icon = if is_playing { Icon::Pause } else { Icon::Play };
            let icon_rect = Rect::from_center_size(
                idx_rect.center(),
                Vec2::splat(13.0 * (0.90 + 0.10 * hover_t)),
            );
            let base_fg = if is_current {
                palette.primary_hover
            } else {
                theme::TEXT_PRIMARY
            };
            icons::paint_icon(
                ui.painter(),
                icon_rect,
                icon,
                theme::with_alpha(base_fg, hover_icon_alpha),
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
        let title_right =
            (row_rect.max.x - right_cluster_w - album_w - 12.0).max(title_left + 80.0);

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
                        palette.primary_hover
                    } else {
                        theme::TEXT_PRIMARY
                    }),
            )
            .truncate(),
        );
        let links = track.artist_links();
        if clickable_artists_line(
            &mut title_ui,
            &palette,
            &links,
            12.0,
            theme::TEXT_SECONDARY,
            actions,
        ) {
            clicked_sub_button = true;
        }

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
        let mut actions_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(actions_rect)
                .layout(Layout::right_to_left(Align::Center)),
        );
        actions_ui.spacing_mut().item_spacing.x = 4.0;
        {
            let ui = &mut actions_ui;
            ui.allocate_ui_with_layout(
                vec2(44.0, row_height),
                Layout::right_to_left(Align::Center),
                |ui| {
                    ui.label(
                        RichText::new(track.duration_display())
                            .size(12.0)
                            .monospace()
                            .color(if is_current {
                                palette.primary_hover
                            } else {
                                theme::TEXT_MUTED
                            }),
                    );
                },
            );

            let disliked = track.like_status == LikeStatus::Disliked;
            let dislike_color = if disliked {
                palette.primary
            } else {
                theme::lerp_rgba(theme::TEXT_MUTED, theme::TEXT_SECONDARY, hover_t)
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

            let liked = track.like_status == LikeStatus::Liked;
            let like_color = if liked {
                palette.primary
            } else {
                theme::lerp_rgba(theme::TEXT_MUTED, theme::TEXT_SECONDARY, hover_t)
            };
            if icons::like_icon_button(
                ui,
                if liked {
                    Icon::ThumbsUpFilled
                } else {
                    Icon::ThumbsUp
                },
                26.0,
                14.0,
                like_color,
                palette.primary_hover,
                None,
                "Like",
                &track.video_id,
            )
            .clicked()
            {
                clicked_sub_button = true;
                actions.push(UiAction::RateTrack {
                    video_id: track.video_id.clone(),
                    target: LikeStatus::Liked,
                });
            }

            // Inline quick-action buttons fading smoothly in on row hover
            if hover_t > 0.02 {
                ui.scope(|ui| {
                    ui.multiply_opacity(hover_t);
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
                });
            }
        }
    }

    if row_resp.clicked() && !clicked_sub_button {
        if is_current {
            actions.push(UiAction::TogglePlayPause);
        } else {
            actions.push(on_play());
        }
    }

    row_resp.context_menu(|ui| render_track_context_menu(ui, track, actions));
}

/// Tasteful guest sign-in prompt card used on Liked Songs and Playlists pages.
pub fn render_sign_in_prompt(
    ui: &mut Ui,
    palette: &AlbumPalette,
    icon: Icon,
    title: &str,
    description: &str,
    actions: &mut Vec<UiAction>,
) {
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        Frame::new()
            .fill(palette.bg_surface)
            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::symmetric(36, 32))
            .show(ui, |ui| {
                ui.set_max_width(420.0);
                ui.vertical_centered(|ui| {
                    let (emblem_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
                    ui.painter()
                        .circle_filled(emblem_rect.center(), 28.0, palette.primary_soft);
                    let icon_rect =
                        Rect::from_center_size(emblem_rect.center(), Vec2::splat(26.0));
                    icons::paint_icon(ui.painter(), icon_rect, icon, palette.primary);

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
                    if theme::accent_pill_button(ui, palette, "Sign in with Google").clicked() {
                        actions.push(UiAction::OpenAuthModal);
                    }
                });
            });
    });
}

/// Tasteful inline error card with a retry button.
pub fn render_error_banner(
    ui: &mut Ui,
    palette: &AlbumPalette,
    message: &str,
    on_retry: impl FnOnce(),
) {
    Frame::new()
        .fill(Color32::from_rgb(0x26, 0x16, 0x1A))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x5C, 0x26, 0x30)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(message)
                        .size(13.0)
                        .color(theme::TEXT_PRIMARY),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::pill_button(ui, palette, "Retry", false).clicked() {
                        on_retry();
                    }
                });
            });
        });
}

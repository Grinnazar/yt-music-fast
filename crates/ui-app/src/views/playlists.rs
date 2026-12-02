use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, RichText, ScrollArea, Sense, Ui,
    Vec2, vec2,
};

use crate::app::{NavTab, UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme;
use crate::views;

/// Playlists library grid AND full Playlist / Album Detail sub-view.
pub fn render(app: &mut YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    if app.playlist_detail.browse_id.is_some() {
        render_detail(app, ui, actions);
    } else {
        render_grid(app, ui, actions);
    }
}

fn render_grid(app: &mut YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    let palette = app.palette();

    Frame::new()
        .inner_margin(Margin::symmetric(28, 20))
        .show(ui, |ui| {
            if app.account.is_none() {
                ui.horizontal(|ui| {
                    views::render_nav_history_buttons(app, ui, actions);
                });
                ui.add_space(8.0);
                views::render_sign_in_prompt(
                    ui,
                    &palette,
                    Icon::Playlist,
                    "Sign in to view your Playlists",
                    "Access all of your personal and saved YouTube Music playlists in one fast desktop library.",
                    actions,
                );
                return;
            }

            ui.horizontal(|ui| {
                views::render_nav_history_buttons(app, ui, actions);
                ui.add_space(10.0);

                ui.label(
                    RichText::new("Playlists")
                        .size(25.0)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );
                ui.add_space(10.0);
                if !app.playlists.is_empty() {
                    theme::badge(
                        ui,
                        &palette,
                        &format!("{} saved", app.playlists.len()),
                        false,
                    );
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::icon_button(
                        ui,
                        Icon::Refresh,
                        32.0,
                        16.0,
                        theme::TEXT_SECONDARY,
                        palette.primary_hover,
                        Some(palette.bg_surface),
                        "Refresh playlists",
                    )
                    .clicked()
                    {
                        actions.push(UiAction::RefreshPlaylists);
                    }
                });
            });

            ui.add_space(18.0);

            if let Some(err) = app.playlists_error.clone() {
                views::render_error_banner(
                    ui,
                    &palette,
                    &format!("Couldn't load playlists: {err}"),
                    || actions.push(UiAction::RefreshPlaylists),
                );
                ui.add_space(12.0);
            }

            if app.playlists_loading && app.playlists.is_empty() {
                ui.add_space(28.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Loading your library playlists…")
                            .size(14.0)
                            .color(theme::TEXT_SECONDARY),
                    );
                });
                return;
            }

            if app.playlists.is_empty() {
                ui.label(
                    RichText::new("No playlists in your library yet.")
                        .size(14.0)
                        .color(theme::TEXT_MUTED),
                );
                return;
            }

            let playlists = app.playlists.clone();
            let card_stride = 182.0;
            let cols = ((ui.available_width() / card_stride).floor() as usize).max(1);

            ScrollArea::vertical()
                .id_salt("playlists_grid_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for row in playlists.chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 14.0;
                            for pl in row {
                                views::render_playlist_card(
                                    app,
                                    ui,
                                    pl,
                                    NavTab::Playlists,
                                    actions,
                                );
                            }
                        });
                        ui.add_space(14.0);
                    }
                });
        });
}

fn render_detail(app: &mut YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    let palette = app.palette();

    Frame::new()
        .inner_margin(Margin::symmetric(28, 20))
        .show(ui, |ui| {
            // Navigation history bar
            ui.horizontal(|ui| {
                views::render_nav_history_buttons(app, ui, actions);
                ui.add_space(10.0);
                let back_label = match app.playlist_detail.return_to {
                    Some(NavTab::Artist) => "Back to Artist",
                    Some(NavTab::Discover) => "Back to Discover",
                    Some(NavTab::Search) => "Back to Search",
                    Some(NavTab::LikedSongs) => "Back to Liked Songs",
                    _ => "All Playlists",
                };
                if theme::pill_button(ui, &palette, back_label, false).clicked() {
                    actions.push(UiAction::ClosePlaylistDetail);
                }
            });

            ui.add_space(14.0);

            if let Some(err) = app.playlist_detail.error.clone() {
                let fallback_summary = app.playlist_detail.summary_fallback.clone();
                let return_to = app.playlist_detail.return_to.unwrap_or(NavTab::Playlists);
                views::render_error_banner(
                    ui,
                    &palette,
                    &format!("Couldn't load playlist: {err}"),
                    || {
                        if let Some(summary) = fallback_summary {
                            actions.push(UiAction::OpenPlaylist { summary, return_to });
                        }
                    },
                );
                ui.add_space(12.0);
            }

            let detail_opt = app.playlist_detail.detail.clone();
            let fallback = app.playlist_detail.summary_fallback.clone();
            let title = detail_opt
                .as_ref()
                .map(|d| d.title.as_str())
                .or_else(|| fallback.as_ref().map(|s| s.title.as_str()))
                .unwrap_or("Playlist")
                .to_owned();
            let subtitle = detail_opt
                .as_ref()
                .map(|d| d.subtitle.as_str())
                .or_else(|| fallback.as_ref().map(|s| s.subtitle.as_str()))
                .unwrap_or("")
                .to_owned();
            let description = detail_opt.as_ref().and_then(|d| d.description.clone());
            let thumb_url = detail_opt
                .as_ref()
                .and_then(|d| d.thumbnail_url.clone())
                .or_else(|| fallback.as_ref().and_then(|s| s.thumbnail_url.clone()));
            let browse_seed = app
                .playlist_detail
                .browse_id
                .clone()
                .unwrap_or_else(|| title.clone());
            let tracks = detail_opt
                .as_ref()
                .map(|d| d.tracks.clone())
                .unwrap_or_default();
            let has_more = detail_opt
                .as_ref()
                .is_some_and(|d| d.continuation.is_some());
            let header_artists = fallback
                .as_ref()
                .map(|s| s.artist_refs.clone())
                .unwrap_or_default();

            let is_album = browse_seed.starts_with("MPREb_")
                || subtitle.to_ascii_lowercase().contains("album")
                || subtitle.to_ascii_lowercase().contains("single")
                || subtitle.to_ascii_lowercase().contains("ep");
            let badge_label = if is_album { "ALBUM" } else { "PLAYLIST" };

            // Use this specific playlist/album cover's dominant color for the hero banner!
            let hero_pal = thumb_url
                .as_deref()
                .and_then(|u| app.art_cache.palette(u))
                .unwrap_or(palette);

            ScrollArea::vertical()
                .id_salt(("playlist_detail_scroll", &browse_seed))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let avail_w = ui.available_width();
                    let hero_h_id = ui.id().with(("pl_hero_h", &browse_seed));
                    let prev_h = ui
                        .ctx()
                        .data_mut(|d| d.get_temp::<f32>(hero_h_id))
                        .unwrap_or(184.0);
                    let hero_bg = Rect::from_min_size(ui.cursor().min, vec2(avail_w, prev_h));
                    theme::paint_hero_card_backdrop(ui.painter(), hero_bg, 14.0, &hero_pal);

                    let resp = Frame::new()
                        .fill(Color32::TRANSPARENT)
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::same(22))
                        .show(ui, |ui| {
                            ui.set_width((avail_w - 44.0).max(200.0));
                            ui.horizontal(|ui| {
                                let (art_rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(138.0), Sense::hover());
                                ui.painter().rect_filled(
                                    art_rect.expand(3.0),
                                    CornerRadius::same(13),
                                    hero_pal.primary_alpha(48),
                                );
                                app.art_cache.paint_thumbnail(
                                    ui,
                                    art_rect,
                                    thumb_url.as_deref(),
                                    CornerRadius::same(10),
                                    &browse_seed,
                                );

                                ui.add_space(18.0);
                                ui.vertical(|ui| {
                                    theme::badge(ui, &hero_pal, badge_label, is_album);
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(&title)
                                            .size(25.0)
                                            .strong()
                                            .color(theme::TEXT_PRIMARY),
                                    );
                                    if !header_artists.is_empty() {
                                        ui.add_space(2.0);
                                        views::clickable_artists_line(
                                            ui,
                                            &hero_pal,
                                            &header_artists,
                                            13.5,
                                            theme::TEXT_PRIMARY,
                                            actions,
                                        );
                                    }
                                    if !subtitle.is_empty() {
                                        ui.add_space(2.0);
                                        ui.label(
                                            RichText::new(&subtitle)
                                                .size(13.0)
                                                .color(theme::TEXT_SECONDARY),
                                        );
                                    }
                                    if let Some(desc) = &description {
                                        if !desc.is_empty() {
                                            ui.add_space(4.0);
                                            ui.label(
                                                RichText::new(desc)
                                                    .size(12.5)
                                                    .color(theme::TEXT_MUTED),
                                            );
                                        }
                                    }
                                    ui.add_space(12.0);

                                    ui.horizontal(|ui| {
                                        if theme::accent_pill_button(ui, &hero_pal, "Play All")
                                            .clicked()
                                            && !tracks.is_empty()
                                        {
                                            actions.push(UiAction::PlayTrack {
                                                track: tracks[0].clone(),
                                                queue: tracks.clone(),
                                                index: 0,
                                            });
                                        }
                                        if theme::pill_button(ui, &hero_pal, "Shuffle Play", false)
                                            .clicked()
                                            && !tracks.is_empty()
                                        {
                                            actions.push(UiAction::ShufflePlayTracks(
                                                tracks.clone(),
                                            ));
                                        }
                                        if !tracks.is_empty() {
                                            ui.add_space(6.0);
                                            ui.label(
                                                RichText::new(format!("{} tracks", tracks.len()))
                                                    .size(12.5)
                                                    .color(theme::TEXT_MUTED),
                                            );
                                        }
                                    });
                                });
                            });
                        });
                    let actual_h = resp.response.rect.height();
                    ui.ctx().data_mut(|d| d.insert_temp(hero_h_id, actual_h));
                    if (actual_h - prev_h).abs() > 0.5 {
                        ui.ctx().request_repaint();
                    }

                    ui.add_space(18.0);

                    if app.playlist_detail.loading && tracks.is_empty() {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Loading tracks…")
                                    .size(14.0)
                                    .color(theme::TEXT_SECONDARY),
                            );
                        });
                        return;
                    }

                    if tracks.is_empty() {
                        ui.label(
                            RichText::new("No playable tracks found in this collection.")
                                .size(14.0)
                                .color(theme::TEXT_MUTED),
                        );
                        return;
                    }

                    views::liked::render_table_header(ui, &palette, !is_album);
                    ui.add_space(6.0);

                    for (idx, track) in tracks.iter().enumerate() {
                        let queue_clone = tracks.clone();
                        let track_clone = track.clone();
                        views::render_track_row(
                            app,
                            ui,
                            idx,
                            track,
                            !is_album,
                            move || UiAction::PlayTrack {
                                track: track_clone,
                                queue: queue_clone,
                                index: idx,
                            },
                            actions,
                        );
                    }

                    if has_more {
                        ui.add_space(16.0);
                        ui.vertical_centered(|ui| {
                            if app.playlist_detail.loading_more {
                                ui.spinner();
                            } else if theme::pill_button(ui, &palette, "Load more tracks", false)
                                .clicked()
                            {
                                actions.push(UiAction::LoadMorePlaylistDetail);
                            }
                        });
                        ui.add_space(16.0);
                    }
                });
        });
}

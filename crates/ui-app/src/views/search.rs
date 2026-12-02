use egui::{
    Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, Stroke, TextEdit, Ui, Vec2, vec2,
};
use ytm_core::{ArtistSummary, HomeItem, SearchFilter};

use crate::app::{NavTab, UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme::{self, AlbumPalette};
use crate::views;

/// Search page: nav history, rounded search input (Enter + Ctrl+F), filter pills,
/// featured Top Artist / Top Result card, clickable Artists shelf, Songs, and Playlists & Albums.
pub fn render(app: &mut YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    let palette = app.palette();

    Frame::new()
        .inner_margin(Margin::symmetric(28, 20))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                views::render_nav_history_buttons(app, ui, actions);
                ui.add_space(10.0);
                ui.label(
                    RichText::new("Search")
                        .size(25.0)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );
            });
            ui.add_space(12.0);

            // Sleek rounded search bar
            let mut trigger_search = false;
            Frame::new()
                .fill(palette.bg_surface)
                .stroke(Stroke::new(1.0_f32, palette.border_strong))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width().min(700.0));
                    ui.horizontal(|ui| {
                        let (ir, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                        icons::paint_icon(
                            ui.painter(),
                            Rect::from_center_size(ir.center(), Vec2::splat(16.0)),
                            Icon::Search,
                            theme::TEXT_MUTED,
                        );
                        ui.add_space(4.0);

                        let edit_w = (ui.available_width() - 96.0).max(160.0);
                        let resp = ui.add_sized(
                            vec2(edit_w, 26.0),
                            TextEdit::singleline(&mut app.search_query)
                                .frame(false)
                                .hint_text(
                                    RichText::new("Search songs, artists, albums, or playlists…")
                                        .color(theme::TEXT_MUTED),
                                )
                                .font(egui::FontId::proportional(14.5)),
                        );

                        if app.focus_search_input {
                            resp.request_focus();
                            app.focus_search_input = false;
                        }

                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            trigger_search = true;
                        }

                        if !app.search_query.is_empty()
                            && icons::icon_button(
                                ui,
                                Icon::Close,
                                24.0,
                                12.0,
                                theme::TEXT_MUTED,
                                theme::TEXT_PRIMARY,
                                None,
                                "Clear",
                            )
                            .clicked()
                        {
                            app.search_query.clear();
                        }

                        if theme::accent_pill_button(ui, &palette, "Search").clicked() {
                            trigger_search = true;
                        }
                    });
                });

            if trigger_search {
                actions.push(UiAction::SubmitSearch);
            }

            ui.add_space(12.0);

            // Filter pills
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                let filters = [
                    (SearchFilter::All, "All"),
                    (SearchFilter::Songs, "Songs"),
                    (SearchFilter::Artists, "Artists"),
                    (SearchFilter::Albums, "Albums"),
                    (SearchFilter::Playlists, "Playlists"),
                ];
                for (filter, label) in filters {
                    if theme::pill_button(ui, &palette, label, app.search_filter == filter)
                        .clicked()
                    {
                        actions.push(UiAction::SetSearchFilter(filter));
                    }
                }
            });

            ui.add_space(18.0);

            if let Some(err) = app.search_error.clone() {
                views::render_error_banner(
                    ui,
                    &palette,
                    &format!("Search failed: {err}"),
                    || actions.push(UiAction::SubmitSearch),
                );
                ui.add_space(12.0);
            }

            if app.search_loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Searching YouTube Music…")
                            .size(14.0)
                            .color(theme::TEXT_SECONDARY),
                    );
                });
                return;
            }

            let Some(results) = app.search_results.clone() else {
                ui.add_space(36.0);
                ui.vertical_centered(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
                    icons::paint_icon(ui.painter(), r, Icon::Search, theme::TEXT_MUTED);
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Find any track, album, artist, or playlist")
                            .size(16.0)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Press Enter to search · Use Ctrl+F anytime to jump here")
                            .size(13.0)
                            .color(theme::TEXT_MUTED),
                    );
                });
                return;
            };

            if results.top_result.is_none()
                && results.top_artist.is_none()
                && results.tracks.is_empty()
                && results.artists.is_empty()
                && results.playlists.is_empty()
            {
                ui.label(
                    RichText::new(
                        "No matching results found. Try a broader query or switch filters.",
                    )
                    .size(14.0)
                    .color(theme::TEXT_MUTED),
                );
                return;
            }

            ScrollArea::vertical()
                .id_salt("search_results_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // Featured Top Result (Artist OR Song/Collection)
                    if let Some(top_artist) = &results.top_artist {
                        theme::section_header(ui, "Top Result", None);
                        ui.add_space(10.0);
                        render_top_artist(app, ui, top_artist, &palette, actions);
                        ui.add_space(22.0);
                    } else if let Some(top) = &results.top_result {
                        theme::section_header(ui, "Top Result", None);
                        ui.add_space(10.0);
                        render_top_result(app, ui, top, &palette, actions);
                        ui.add_space(22.0);
                    }

                    // Clickable Artists section
                    if !results.artists.is_empty() {
                        let count = format!("{} artists", results.artists.len());
                        theme::section_header(ui, "Artists", Some(&count));
                        ui.add_space(10.0);

                        ScrollArea::horizontal()
                            .id_salt("search_artists_shelf")
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 14.0;
                                    for artist in &results.artists {
                                        views::render_artist_card(app, ui, artist, actions);
                                    }
                                });
                            });
                        ui.add_space(24.0);
                    }

                    // Songs list (with clickable artists on every row!)
                    if !results.tracks.is_empty() {
                        let count = format!("{} tracks", results.tracks.len());
                        theme::section_header(ui, "Songs", Some(&count));
                        ui.add_space(10.0);

                        for (idx, track) in results.tracks.iter().enumerate() {
                            let track_clone = track.clone();
                            views::render_track_row(
                                app,
                                ui,
                                idx,
                                track,
                                true,
                                move || UiAction::PlayTrackWithRadio(track_clone),
                                actions,
                            );
                        }
                        ui.add_space(22.0);
                    }

                    // Playlists & Albums
                    if !results.playlists.is_empty() {
                        let count = format!("{} collections", results.playlists.len());
                        theme::section_header(ui, "Playlists & Albums", Some(&count));
                        ui.add_space(10.0);

                        let card_stride = 182.0;
                        let cols = ((ui.available_width() / card_stride).floor() as usize).max(1);
                        for row in results.playlists.chunks(cols) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 14.0;
                                for pl in row {
                                    views::render_playlist_card(
                                        app,
                                        ui,
                                        pl,
                                        NavTab::Search,
                                        actions,
                                    );
                                }
                            });
                            ui.add_space(14.0);
                        }
                    }
                });
        });
}

fn render_top_artist(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    artist: &ArtistSummary,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    let card_pal = artist
        .thumbnail_url
        .as_deref()
        .and_then(|u| app.art_cache.palette(u))
        .unwrap_or(*palette);

    let card_w = ui.available_width().min(560.0);
    let card_h_id = ui.id().with("top_artist_h");
    let prev_h = ui
        .ctx()
        .data_mut(|d| d.get_temp::<f32>(card_h_id))
        .unwrap_or(126.0);
    let bg_rect = Rect::from_min_size(ui.cursor().min, vec2(card_w, prev_h));
    theme::paint_hero_card_backdrop(ui.painter(), bg_rect, 14.0, &card_pal);

    let resp = Frame::new()
        .fill(Color32::TRANSPARENT)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width((card_w - 32.0).max(200.0));
            ui.horizontal(|ui| {
                let (avatar_rect, av_resp) =
                    ui.allocate_exact_size(Vec2::splat(92.0), Sense::click());
                let av_resp = av_resp.on_hover_cursor(CursorIcon::PointingHand);
                ui.painter().circle_filled(
                    avatar_rect.center(),
                    48.0,
                    card_pal.primary_alpha(44),
                );
                if let Some(url) = artist.thumbnail_url.as_deref() {
                    app.art_cache.paint_thumbnail(
                        ui,
                        avatar_rect,
                        Some(url),
                        CornerRadius::same(46),
                        &artist.browse_id,
                    );
                } else {
                    icons::paint_artist_placeholder(
                        ui.painter(),
                        avatar_rect,
                        &card_pal,
                        &artist.name,
                    );
                }
                ui.painter().circle_stroke(
                    avatar_rect.center(),
                    46.5,
                    Stroke::new(1.8_f32, card_pal.primary),
                );

                if av_resp.clicked() {
                    actions.push(UiAction::OpenArtist {
                        name: artist.name.clone(),
                        browse_id: if artist.browse_id.is_empty() {
                            None
                        } else {
                            Some(artist.browse_id.clone())
                        },
                    });
                }

                ui.add_space(16.0);
                ui.vertical(|ui| {
                    theme::badge(ui, &card_pal, "ARTIST", true);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(&artist.name)
                            .size(20.0)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                    if !artist.subtitle.is_empty() {
                        ui.label(
                            RichText::new(&artist.subtitle)
                                .size(12.8)
                                .color(theme::TEXT_SECONDARY),
                        );
                    }
                    ui.add_space(8.0);
                    if theme::accent_pill_button(ui, &card_pal, "Open Artist Page").clicked() {
                        actions.push(UiAction::OpenArtist {
                            name: artist.name.clone(),
                            browse_id: if artist.browse_id.is_empty() {
                                None
                            } else {
                                Some(artist.browse_id.clone())
                            },
                        });
                    }
                });
            });
        });

    let actual_h = resp.response.rect.height();
    ui.ctx().data_mut(|d| d.insert_temp(card_h_id, actual_h));
    if (actual_h - prev_h).abs() > 0.5 {
        ui.ctx().request_repaint();
    }
}

fn render_top_result(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    item: &HomeItem,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    let card_pal = match item {
        HomeItem::Track(t) => t
            .thumbnail_url
            .as_deref()
            .and_then(|u| app.art_cache.palette(u))
            .unwrap_or(*palette),
        HomeItem::Playlist(pl) => pl
            .thumbnail_url
            .as_deref()
            .and_then(|u| app.art_cache.palette(u))
            .unwrap_or(*palette),
    };

    Frame::new()
        .fill(card_pal.bg_surface)
        .stroke(Stroke::new(1.0_f32, card_pal.border_strong))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_max_width(560.0);
            ui.horizontal(|ui| match item {
                HomeItem::Track(track) => {
                    let (art_rect, _) = ui.allocate_exact_size(Vec2::splat(88.0), Sense::hover());
                    app.art_cache.paint_thumbnail(
                        ui,
                        art_rect,
                        track.thumbnail_url.as_deref(),
                        CornerRadius::same(8),
                        &track.video_id,
                    );
                    ui.add_space(14.0);
                    ui.vertical(|ui| {
                        theme::badge(ui, &card_pal, "SONG", true);
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&track.title)
                                .size(18.0)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                        ui.horizontal(|ui| {
                            let links = track.artist_links();
                            views::clickable_artists_line(
                                ui,
                                &card_pal,
                                &links,
                                13.0,
                                theme::TEXT_SECONDARY,
                                actions,
                            );
                            ui.label(
                                RichText::new(format!("· {}", track.duration_display()))
                                    .size(12.5)
                                    .color(theme::TEXT_MUTED),
                            );
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if theme::accent_pill_button(ui, &card_pal, "Play").clicked() {
                                actions.push(UiAction::PlayTrackWithRadio(track.clone()));
                            }
                            if theme::pill_button(ui, &card_pal, "Play Next", false).clicked() {
                                actions.push(UiAction::PlayNext(track.clone()));
                            }
                            if theme::pill_button(ui, &card_pal, "Add to Queue", false).clicked() {
                                actions.push(UiAction::Enqueue(track.clone()));
                            }
                        });
                    });
                }
                HomeItem::Playlist(pl) => {
                    let (art_rect, _) = ui.allocate_exact_size(Vec2::splat(88.0), Sense::hover());
                    app.art_cache.paint_thumbnail(
                        ui,
                        art_rect,
                        pl.thumbnail_url.as_deref(),
                        CornerRadius::same(8),
                        &pl.browse_id,
                    );
                    ui.add_space(14.0);
                    ui.vertical(|ui| {
                        theme::badge(ui, &card_pal, "COLLECTION", false);
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&pl.title)
                                .size(18.0)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                        if !pl.subtitle.is_empty() {
                            ui.label(
                                RichText::new(&pl.subtitle)
                                    .size(13.0)
                                    .color(theme::TEXT_SECONDARY),
                            );
                        }
                        ui.add_space(8.0);
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            if theme::accent_pill_button(ui, &card_pal, "Open Playlist").clicked()
                            {
                                actions.push(UiAction::OpenPlaylist {
                                    summary: pl.clone(),
                                    return_to: NavTab::Search,
                                });
                            }
                        });
                    });
                }
            });
        });
}

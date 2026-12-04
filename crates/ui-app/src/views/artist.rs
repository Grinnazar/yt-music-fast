use egui::{
    Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, Stroke, Ui, Vec2, pos2, vec2,
};
use ytm_core::{ArtistDetail, PlaylistSummary};

use crate::anim;
use crate::app::{NavTab, UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme::{self, AlbumPalette};
use crate::views;

/// Full Artist page:
/// - Immersive Artist Hero Banner (banner art + lush dynamic gradient scrim + circular avatar +
///   verified artist badge + subscriber count + expandable bio + Play Top Songs & Shuffle)
/// - Top Songs numbered interactive table + "See all songs" button
/// - Albums horizontal interactive shelf
/// - Singles & EPs horizontal interactive shelf
/// - Fans Might Also Like (Related Artists) circular avatar shelf
pub fn render(app: &mut YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    let palette = app.palette();

    Frame::new()
        .inner_margin(Margin::symmetric(28, 20))
        .show(ui, |ui| {
            // Top bar with Back / Forward navigation buttons & contextual breadcrumb
            ui.horizontal(|ui| {
                views::render_nav_history_buttons(app, ui, actions);
                ui.add_space(10.0);
                let title_crumb = app
                    .artist_page
                    .detail
                    .as_ref()
                    .map(|d| d.name.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(app.artist_page.requested_name.as_str());
                if !title_crumb.is_empty() {
                    ui.label(
                        RichText::new(format!("Artist · {title_crumb}"))
                            .size(13.0)
                            .color(theme::TEXT_SECONDARY),
                    );
                }
            });

            ui.add_space(14.0);

            if let Some(err) = app.artist_page.error.clone() {
                views::render_error_banner(
                    ui,
                    &palette,
                    &format!("Couldn't load artist page: {err}"),
                    || actions.push(UiAction::RetryArtist),
                );
                ui.add_space(14.0);
            }

            if app.artist_page.loading && app.artist_page.detail.is_none() {
                render_loading_state(app, ui, &palette);
                return;
            }

            let Some(artist) = app.artist_page.detail.clone() else {
                ui.add_space(48.0);
                ui.vertical_centered(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                    ui.painter()
                        .circle_filled(r.center(), 26.0, palette.bg_surface);
                    icons::paint_icon(
                        ui.painter(),
                        Rect::from_center_size(r.center(), Vec2::splat(24.0)),
                        Icon::Artist,
                        theme::TEXT_MUTED,
                    );
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new("Select any artist to explore their catalog")
                            .size(16.0)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                });
                return;
            };

            // Hero palette: prefer this artist's own banner/avatar dominant color if decoded!
            let hero_pal = artist
                .banner_url
                .as_deref()
                .and_then(|u| app.art_cache.palette(u))
                .or_else(|| {
                    artist
                        .thumbnail_url
                        .as_deref()
                        .and_then(|u| app.art_cache.palette(u))
                })
                .unwrap_or(palette);

            ScrollArea::vertical()
                .id_salt(("artist_page_scroll", &artist.browse_id, &artist.name))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // 1. Immersive Artist Hero Banner
                    render_artist_hero(app, ui, &artist, &hero_pal, actions);
                    ui.add_space(20.0);

                    // 2. Top Songs Section
                    if !artist.top_songs.is_empty() {
                        ui.horizontal(|ui| {
                            let count = format!("{} songs", artist.top_songs.len());
                            theme::section_header(ui, "Top Songs", Some(&count));

                            if let Some(top_browse_id) = &artist.top_songs_browse_id {
                                let bid = top_browse_id.clone();
                                let artist_name = artist.name.clone();
                                let thumb = artist.thumbnail_url.clone();
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if theme::pill_button(ui, &hero_pal, "See all songs", false)
                                        .clicked()
                                    {
                                        actions.push(UiAction::OpenPlaylist {
                                            summary: PlaylistSummary {
                                                browse_id: bid.clone(),
                                                playlist_id: bid.trim_start_matches("VL").to_owned(),
                                                title: format!("{artist_name} — All Songs"),
                                                subtitle: "Top tracks".to_owned(),
                                                track_count: None,
                                                thumbnail_url: thumb,
                                                artist_refs: vec![ytm_core::ArtistRef {
                                                    name: artist_name,
                                                    browse_id: Some(artist.browse_id.clone()),
                                                }],
                                            },
                                            return_to: NavTab::Artist,
                                        });
                                    }
                                });
                            }
                        });
                        ui.add_space(10.0);

                        views::liked::render_table_header(ui, &palette, true);
                        ui.add_space(6.0);

                        for (idx, track) in artist.top_songs.iter().enumerate() {
                            let queue_clone = artist.top_songs.clone();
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
                        ui.add_space(28.0);
                    }

                    // 3. Albums Shelf
                    if !artist.albums.is_empty() {
                        let count = format!("{} albums", artist.albums.len());
                        theme::section_header(ui, "Albums", Some(&count));
                        ui.add_space(10.0);

                        ScrollArea::horizontal()
                            .id_salt(("artist_albums_shelf", &artist.browse_id))
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 14.0;
                                    for album in &artist.albums {
                                        views::render_playlist_card(
                                            app,
                                            ui,
                                            album,
                                            NavTab::Artist,
                                            actions,
                                        );
                                    }
                                });
                            });
                        ui.add_space(26.0);
                    }

                    // 4. Singles & EPs Shelf
                    if !artist.singles.is_empty() {
                        let count = format!("{} releases", artist.singles.len());
                        theme::section_header(ui, "Singles & EPs", Some(&count));
                        ui.add_space(10.0);

                        ScrollArea::horizontal()
                            .id_salt(("artist_singles_shelf", &artist.browse_id))
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 14.0;
                                    for single in &artist.singles {
                                        views::render_playlist_card(
                                            app,
                                            ui,
                                            single,
                                            NavTab::Artist,
                                            actions,
                                        );
                                    }
                                });
                            });
                        ui.add_space(26.0);
                    }

                    // 5. Fans Might Also Like (Related Artists)
                    if !artist.related_artists.is_empty() {
                        let count = format!("{} artists", artist.related_artists.len());
                        theme::section_header(ui, "Fans Might Also Like", Some(&count));
                        ui.add_space(10.0);

                        ScrollArea::horizontal()
                            .id_salt(("artist_related_shelf", &artist.browse_id))
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 14.0;
                                    for rel in &artist.related_artists {
                                        views::render_artist_card(app, ui, rel, actions);
                                    }
                                });
                            });
                        ui.add_space(24.0);
                    }
                });
        });
}

fn render_loading_state(app: &YtMusicApp, ui: &mut Ui, palette: &AlbumPalette) {
    let name = if app.artist_page.requested_name.is_empty() {
        "Artist"
    } else {
        app.artist_page.requested_name.as_str()
    };

    let avail_w = ui.available_width();
    let (hero_rect, _) = ui.allocate_exact_size(vec2(avail_w, 180.0), Sense::hover());
    theme::paint_hero_card_backdrop(ui.painter(), hero_rect, 16.0, palette);

    let inner = hero_rect.shrink(24.0);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let (avatar_r, _) = child.allocate_exact_size(Vec2::splat(112.0), Sense::hover());
    icons::paint_artist_placeholder(child.painter(), avatar_r, palette, name);
    child.add_space(20.0);
    child.vertical(|ui| {
        ui.add_space(18.0);
        ui.label(
            RichText::new(name)
                .size(28.0)
                .strong()
                .color(theme::TEXT_PRIMARY),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spinner();
            ui.add_space(8.0);
            ui.label(
                RichText::new("Loading artist profile, top songs & discography…")
                    .size(13.5)
                    .color(theme::TEXT_SECONDARY),
            );
        });
    });
}

fn render_artist_hero(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    artist: &ArtistDetail,
    hero_pal: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    let avail_w = ui.available_width();
    let desc_raw = artist.description.as_deref().unwrap_or("").trim();
    let has_long_bio = desc_raw.chars().count() > 165;
    let bio_expanded = app.artist_page.bio_expanded;

    let hero_h_id = ui.id().with(("artist_hero_h", &artist.browse_id, bio_expanded));
    let prev_h = ui
        .ctx()
        .data_mut(|d| d.get_temp::<f32>(hero_h_id))
        .unwrap_or(if bio_expanded { 256.0 } else { 214.0 });
    let bg_rect = Rect::from_min_size(ui.cursor().min, vec2(avail_w, prev_h));

    // Paint banner art + lush dynamic color scrim behind hero content!
    let painted_banner = app.art_cache.paint_banner(
        ui,
        bg_rect,
        artist.banner_url.as_deref(),
        CornerRadius::same(16),
    );
    if painted_banner {
        theme::paint_rounded_gradient_rect(
            ui.painter(),
            bg_rect,
            16.0,
            theme::with_alpha(hero_pal.bg_canvas, 172),
            theme::with_alpha(hero_pal.bg_canvas, 118),
            theme::with_alpha(hero_pal.bg_canvas, 236),
            Stroke::new(
                1.0_f32,
                theme::blend_rgb(hero_pal.border_subtle, hero_pal.primary, 0.40),
            ),
        );
        theme::paint_radial_glow(
            ui.painter(),
            bg_rect,
            pos2(bg_rect.min.x + 120.0, bg_rect.center().y),
            240.0,
            160.0,
            hero_pal.primary_alpha(58),
            Color32::TRANSPARENT,
        );
    } else {
        theme::paint_hero_card_backdrop(ui.painter(), bg_rect, 16.0, hero_pal);
    }

    // Reserve card container dynamically via egui Frame over painted hero artwork backdrop
    let frame_resp = Frame::new()
        .fill(Color32::TRANSPARENT)
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::symmetric(24, 18))
        .show(ui, |ui| {
            ui.set_width((avail_w - 48.0).max(200.0));

            ui.horizontal_top(|ui| {
                // Circular artist avatar with glowing accent ring
                let avatar_size = 122.0;
                let (avatar_rect, _) =
                    ui.allocate_exact_size(Vec2::splat(avatar_size), Sense::hover());
                ui.painter().circle_filled(
                    avatar_rect.center(),
                    avatar_size * 0.5 + 5.0,
                    hero_pal.primary_alpha(48),
                );
                if let Some(thumb) = artist.thumbnail_url.as_deref() {
                    app.art_cache.paint_thumbnail(
                        ui,
                        avatar_rect,
                        Some(thumb),
                        CornerRadius::same((avatar_size * 0.5) as u8),
                        &artist.browse_id,
                    );
                } else {
                    icons::paint_artist_placeholder(
                        ui.painter(),
                        avatar_rect,
                        hero_pal,
                        &artist.name,
                    );
                }
                ui.painter().circle_stroke(
                    avatar_rect.center(),
                    avatar_size * 0.5 + 1.0,
                    Stroke::new(2.0_f32, hero_pal.primary),
                );

                ui.add_space(22.0);

                ui.vertical(|ui| {
                    // Verified Artist pill badge
                    ui.horizontal(|ui| {
                        Frame::new()
                            .fill(hero_pal.primary_soft)
                            .stroke(Stroke::new(1.0_f32, hero_pal.primary))
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::symmetric(9, 3))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    let (ir, _) =
                                        ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                                    icons::paint_icon(
                                        ui.painter(),
                                        ir,
                                        Icon::Verified,
                                        hero_pal.primary_hover,
                                    );
                                    ui.label(
                                        RichText::new("VERIFIED ARTIST")
                                            .size(10.8)
                                            .strong()
                                            .color(hero_pal.primary_hover),
                                    );
                                });
                            });

                        if let Some(subs) = &artist.subscribers {
                            if !subs.is_empty() {
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(subs)
                                        .size(12.5)
                                        .color(theme::TEXT_SECONDARY),
                                );
                            }
                        }
                    });

                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(&artist.name)
                            .size(32.0)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );

                    // Expandable Artist bio description
                    if !desc_raw.is_empty() {
                        ui.add_space(4.0);
                        let shown_bio = if has_long_bio && !bio_expanded {
                            let truncated: String = desc_raw.chars().take(162).collect();
                            format!("{}…", truncated.trim_end())
                        } else {
                            desc_raw.to_owned()
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(shown_bio)
                                    .size(12.8)
                                    .color(theme::TEXT_SECONDARY),
                            )
                            .wrap(),
                        );

                        if has_long_bio {
                            let toggle_label = if bio_expanded {
                                "Show less"
                            } else {
                                "Show more"
                            };
                            let (tr, tresp) = ui.allocate_exact_size(vec2(96.0, 20.0), Sense::click());
                            let tresp = tresp.on_hover_cursor(CursorIcon::PointingHand);
                            let bio_h =
                                anim::hover_t(ui.ctx(), tresp.id.with("bio_h"), tresp.hovered());
                            let base_col =
                                theme::blend_rgb(hero_pal.primary_hover, Color32::WHITE, 0.28);
                            let col = theme::lerp_rgba(base_col, theme::TEXT_PRIMARY, bio_h);
                            ui.painter().text(
                                pos2(tr.min.x, tr.center().y),
                                egui::Align2::LEFT_CENTER,
                                toggle_label,
                                egui::FontId::proportional(12.0),
                                col,
                            );
                            let chevron_rect = Rect::from_center_size(
                                pos2(tr.min.x + 74.0, tr.center().y + 0.5),
                                Vec2::splat(10.5),
                            );
                            icons::paint_icon(
                                ui.painter(),
                                chevron_rect,
                                if bio_expanded {
                                    Icon::ChevronUp
                                } else {
                                    Icon::ChevronDown
                                },
                                col,
                            );
                            if tresp.clicked() {
                                actions.push(UiAction::ToggleArtistBio);
                            }
                        }
                    }

                    ui.add_space(12.0);

                    // Action buttons: Play Top Songs & Shuffle
                    ui.horizontal(|ui| {
                        let has_songs = !artist.top_songs.is_empty();
                        ui.add_enabled_ui(has_songs, |ui| {
                            if theme::accent_pill_button(ui, hero_pal, "Play Top Songs").clicked() {
                                actions.push(UiAction::PlayTrack {
                                    track: artist.top_songs[0].clone(),
                                    queue: artist.top_songs.clone(),
                                    index: 0,
                                });
                            }
                            if theme::pill_button(ui, hero_pal, "Shuffle", false).clicked() {
                                actions.push(UiAction::ShufflePlayTracks(artist.top_songs.clone()));
                            }
                        });
                    });
                });
            });
        });

    let actual_h = frame_resp.response.rect.height();
    ui.ctx().data_mut(|d| d.insert_temp(hero_h_id, actual_h));
    if (actual_h - prev_h).abs() > 0.5 {
        ui.ctx().request_repaint();
    }
}

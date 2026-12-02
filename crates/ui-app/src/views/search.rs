use egui::{
    Align, CornerRadius, Frame, Layout, Margin, Rect, RichText, ScrollArea, Sense, Stroke,
    TextEdit, Ui, Vec2, vec2,
};
use ytm_core::{HomeItem, SearchFilter};

use crate::app::{NavTab, UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme;
use crate::views;

/// Search page: rounded search input (Enter + Ctrl+F), filter pills, Top Result card, Songs, Playlists.
pub fn render(app: &mut YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    Frame::new()
        .inner_margin(Margin::symmetric(28, 22))
        .show(ui, |ui| {
            ui.label(
                RichText::new("Search")
                    .size(26.0)
                    .strong()
                    .color(theme::TEXT_PRIMARY),
            );
            ui.add_space(12.0);

            // Sleek rounded search bar
            let mut trigger_search = false;
            Frame::new()
                .fill(theme::BG_SURFACE)
                .stroke(Stroke::new(1.0_f32, theme::BORDER_STRONG))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width().min(680.0));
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

                        if theme::accent_pill_button(ui, "Search").clicked() {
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
                    (SearchFilter::Playlists, "Playlists"),
                    (SearchFilter::Albums, "Albums"),
                    (SearchFilter::Artists, "Artists"),
                ];
                for (filter, label) in filters {
                    if theme::pill_button(ui, label, app.search_filter == filter).clicked() {
                        actions.push(UiAction::SetSearchFilter(filter));
                    }
                }
            });

            ui.add_space(18.0);

            if let Some(err) = app.search_error.clone() {
                views::render_error_banner(ui, &format!("Search failed: {err}"), || {
                    actions.push(UiAction::SubmitSearch);
                });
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
                && results.tracks.is_empty()
                && results.playlists.is_empty()
            {
                ui.label(
                    RichText::new("No matching results found. Try a broader query or switch filters.")
                        .size(14.0)
                        .color(theme::TEXT_MUTED),
                );
                return;
            }

            ScrollArea::vertical()
                .id_salt("search_results_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // Featured Top Result card
                    if let Some(top) = &results.top_result {
                        theme::section_header(ui, "Top Result", None);
                        ui.add_space(10.0);
                        render_top_result(app, ui, top, actions);
                        ui.add_space(22.0);
                    }

                    // Songs list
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

                        let card_stride = 180.0;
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

fn render_top_result(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    item: &HomeItem,
    actions: &mut Vec<UiAction>,
) {
    Frame::new()
        .fill(theme::BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, theme::BORDER_STRONG))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_max_width(540.0);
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
                        theme::badge(ui, "SONG", true);
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&track.title)
                                .size(18.0)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} · {}",
                                track.artists_display(),
                                track.duration_display()
                            ))
                            .size(13.0)
                            .color(theme::TEXT_SECONDARY),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if theme::accent_pill_button(ui, "Play").clicked() {
                                actions.push(UiAction::PlayTrackWithRadio(track.clone()));
                            }
                            if theme::pill_button(ui, "Play Next", false).clicked() {
                                actions.push(UiAction::PlayNext(track.clone()));
                            }
                            if theme::pill_button(ui, "Add to Queue", false).clicked() {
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
                        theme::badge(ui, "COLLECTION", false);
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
                            if theme::accent_pill_button(ui, "Open Playlist").clicked() {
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

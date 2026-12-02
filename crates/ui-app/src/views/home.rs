use egui::{Align, Frame, Layout, Margin, RichText, ScrollArea, Ui};
use ytm_core::HomeItem;

use crate::app::{DiscoverMode, NavTab, UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme;
use crate::views;

/// Discover view with browser-style nav buttons, Home / Explore switcher, Refresh, and interactive shelves.
pub fn render(app: &mut YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    let palette = app.palette();

    Frame::new()
        .inner_margin(Margin::symmetric(28, 20))
        .show(ui, |ui| {
            // Top bar: Back/Forward + title + Home/Explore pill switcher + Refresh button
            ui.horizontal(|ui| {
                views::render_nav_history_buttons(app, ui, actions);
                ui.add_space(10.0);

                ui.label(
                    RichText::new("Discover")
                        .size(25.0)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );

                ui.add_space(14.0);

                if theme::pill_button(
                    ui,
                    &palette,
                    "Home",
                    app.discover_mode == DiscoverMode::Home,
                )
                .clicked()
                {
                    actions.push(UiAction::SwitchDiscover(DiscoverMode::Home));
                }
                if theme::pill_button(
                    ui,
                    &palette,
                    "Explore",
                    app.discover_mode == DiscoverMode::Explore,
                )
                .clicked()
                {
                    actions.push(UiAction::SwitchDiscover(DiscoverMode::Explore));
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
                        "Refresh feed",
                    )
                    .clicked()
                    {
                        actions.push(UiAction::RefreshDiscover);
                    }
                });
            });

            ui.add_space(16.0);

            let (loading, loading_more, error, sections, has_more) = match app.discover_mode {
                DiscoverMode::Home => (
                    app.home_loading,
                    app.home_loading_more,
                    app.home_error.clone(),
                    app.home_feed.sections.clone(),
                    app.home_feed.continuation.is_some(),
                ),
                DiscoverMode::Explore => (
                    app.explore_loading,
                    false,
                    app.explore_error.clone(),
                    app.explore_feed.sections.clone(),
                    false,
                ),
            };

            if let Some(err) = error {
                views::render_error_banner(
                    ui,
                    &palette,
                    &format!("Couldn't load feed: {err}"),
                    || actions.push(UiAction::RefreshDiscover),
                );
                ui.add_space(12.0);
            }

            if loading && sections.is_empty() {
                ui.add_space(32.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Loading recommendations from YouTube Music…")
                            .size(14.0)
                            .color(theme::TEXT_SECONDARY),
                    );
                });
                return;
            }

            if sections.is_empty() {
                ui.add_space(32.0);
                ui.label(
                    RichText::new("No items available yet. Press Refresh to try again.")
                        .size(14.0)
                        .color(theme::TEXT_MUTED),
                );
                return;
            }

            ScrollArea::vertical()
                .id_salt(("discover_scroll", app.discover_mode as u8))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (sec_idx, section) in sections.iter().enumerate() {
                        if section.items.is_empty() {
                            continue;
                        }
                        let count_label = format!("{} items", section.items.len());
                        theme::section_header(ui, &section.title, Some(&count_label));
                        ui.add_space(10.0);

                        ScrollArea::horizontal()
                            .id_salt(("discover_shelf", app.discover_mode as u8, sec_idx))
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 14.0;
                                    for item in &section.items {
                                        match item {
                                            HomeItem::Track(track) => {
                                                views::render_track_card(app, ui, track, actions);
                                            }
                                            HomeItem::Playlist(pl) => {
                                                views::render_playlist_card(
                                                    app,
                                                    ui,
                                                    pl,
                                                    NavTab::Discover,
                                                    actions,
                                                );
                                            }
                                        }
                                    }
                                });
                            });

                        ui.add_space(24.0);
                    }

                    if has_more {
                        ui.vertical_centered(|ui| {
                            if loading_more {
                                ui.spinner();
                            } else if theme::pill_button(
                                ui,
                                &palette,
                                "Load more recommendations",
                                false,
                            )
                            .clicked()
                            {
                                actions.push(UiAction::LoadMoreDiscover);
                            }
                        });
                        ui.add_space(20.0);
                    }
                });
        });
}

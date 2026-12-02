use egui::{
    Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::app::{NavTab, UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme;

/// Slim 220px left navigation rail with brand header, views, workspace tools, and Google Account card.
pub fn render(app: &mut YtMusicApp, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
    egui::SidePanel::left("sidebar_rail")
        .exact_width(theme::SIDEBAR_WIDTH)
        .resizable(false)
        .frame(
            Frame::new()
                .fill(theme::BG_CHROME)
                .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                .inner_margin(Margin::symmetric(12, 16)),
        )
        .show(ctx, |ui| {
            // Brand header
            ui.horizontal(|ui| {
                let (logo_rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                ui.painter().rect_filled(logo_rect, CornerRadius::same(8), theme::ACCENT);
                let play_rect = Rect::from_center_size(
                    logo_rect.center() + vec2(1.0, 0.0),
                    Vec2::splat(12.0),
                );
                icons::paint_icon(ui.painter(), play_rect, Icon::Play, Color32::WHITE);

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

            ui.add_space(14.0);
            ui.spacing_mut().item_spacing.y = 4.0;

            // Primary navigation
            section_caption(ui, "LIBRARY");
            ui.add_space(2.0);

            nav_item(
                ui,
                Icon::Home,
                "Discover",
                app.active_tab == NavTab::Discover,
                None,
                || actions.push(UiAction::Navigate(NavTab::Discover)),
            );
            nav_item(
                ui,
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
                Icon::Playlist,
                "Playlists",
                app.active_tab == NavTab::Playlists,
                None,
                || actions.push(UiAction::Navigate(NavTab::Playlists)),
            );
            nav_item(
                ui,
                Icon::Search,
                "Search",
                app.active_tab == NavTab::Search,
                Some("Ctrl+F"),
                || actions.push(UiAction::Navigate(NavTab::Search)),
            );

            ui.add_space(12.0);
            section_caption(ui, "NOW PLAYING");
            ui.add_space(2.0);

            let karaoke_active = app.active_tab == NavTab::Karaoke || app.show_karaoke_panel;
            nav_item(
                ui,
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
                Icon::Queue,
                "Up Next Queue",
                app.show_queue_drawer,
                queue_badge.as_deref(),
                || actions.push(UiAction::ToggleQueueDrawer),
            );

            // Push Google Account card cleanly to the bottom of the rail (preserving top-down inner order!)
            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                    render_account_card(app, ui, actions);
                });
            });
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
    icon: Icon,
    label: &str,
    active: bool,
    trailing: Option<&str>,
    on_click: impl FnOnce(),
) {
    let w = ui.available_width();
    let h = 34.0;
    let (rect, response) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let bg = if active {
            theme::BG_SURFACE
        } else if hovered {
            Color32::from_rgb(0x18, 0x1B, 0x24)
        } else {
            Color32::TRANSPARENT
        };

        if bg != Color32::TRANSPARENT {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(8), bg);
        }

        if active {
            let pill = Rect::from_min_size(
                pos2(rect.min.x, rect.min.y + 8.0),
                vec2(3.0, h - 16.0),
            );
            ui.painter()
                .rect_filled(pill, CornerRadius::same(2), theme::ACCENT);
        }

        let icon_color = if active {
            theme::ACCENT
        } else if hovered {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_SECONDARY
        };
        let icon_rect = Rect::from_center_size(
            pos2(rect.min.x + 22.0, rect.center().y),
            Vec2::splat(16.0),
        );
        icons::paint_icon(ui.painter(), icon_rect, icon, icon_color);

        let text_color = if active || hovered {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_SECONDARY
        };
        ui.painter().text(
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

fn render_account_card(app: &mut YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    Frame::new()
        .fill(theme::BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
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
                            theme::BG_ELEVATED,
                            Stroke::new(1.0_f32, theme::BORDER_STRONG),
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
                let (btn_rect, btn_resp) = ui.allocate_exact_size(
                    vec2(ui.available_width(), 28.0),
                    Sense::click(),
                );
                let btn_resp = btn_resp.on_hover_cursor(CursorIcon::PointingHand);
                if ui.is_rect_visible(btn_rect) {
                    let bg = if btn_resp.hovered() {
                        theme::BORDER_SUBTLE
                    } else {
                        theme::BG_CHROME
                    };
                    ui.painter().rect(
                        btn_rect,
                        CornerRadius::same(7),
                        bg,
                        Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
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
                            .circle_filled(icon_rect.center(), 11.0, theme::BG_ELEVATED);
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
                            .color(Color32::WHITE),
                    )
                    .fill(theme::ACCENT)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(vec2(ui.available_width(), 30.0));
                    if ui.add(btn).clicked() {
                        actions.push(UiAction::OpenAuthModal);
                    }
                });
            }
        });
}

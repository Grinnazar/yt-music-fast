use egui::{
    Align, Align2, Color32, CornerRadius, Frame, Id, Layout, Margin, Order, RichText, ScrollArea,
    Sense, Stroke, TextEdit, Ui, Vec2, vec2,
};

use crate::app::{UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme;

/// Clean, trustworthy Google Sign-In modal with 3-step DevTools instructions and local-only privacy notice.
pub fn render(app: &mut YtMusicApp, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
    let screen = ctx.content_rect();

    // Dimmed backdrop covering the window (instant opaque backdrop without fade-in bleed)
    egui::Area::new(Id::new("auth_modal_backdrop"))
        .fixed_pos(screen.min)
        .order(Order::Middle)
        .fade_in(false)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(190));
            if resp.clicked() {
                actions.push(UiAction::CloseAuthModal);
            }
        });

    // Centered dialog card (vertically balanced cleanly above the bottom player bar)
    let modal_w = 512.0_f32.min((screen.width() - 48.0).max(360.0));
    egui::Area::new(Id::new("auth_modal_card"))
        .anchor(Align2::CENTER_CENTER, Vec2::new(0.0, -28.0))
        .order(Order::Foreground)
        .fade_in(false)
        .show(ctx, |ui| {
            Frame::new()
                .fill(theme::BG_SURFACE)
                .stroke(Stroke::new(1.0_f32, theme::BORDER_STRONG))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::symmetric(20, 16))
                .show(ui, |ui| {
                    ui.set_min_width(modal_w);
                    ui.set_max_width(modal_w);

                    // Header row (flush to modal_w)
                    ui.allocate_ui_with_layout(
                        vec2(modal_w, 36.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            let (badge_r, _) =
                                ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                            ui.painter()
                                .circle_filled(badge_r.center(), 15.0, theme::ACCENT_SOFT);
                            icons::paint_icon(
                                ui.painter(),
                                egui::Rect::from_center_size(badge_r.center(), Vec2::splat(14.0)),
                                Icon::SignIn,
                                theme::ACCENT,
                            );
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(
                                    RichText::new("Sign in with Google")
                                        .size(17.5)
                                        .strong()
                                        .color(theme::TEXT_PRIMARY),
                                );
                                ui.label(
                                    RichText::new(
                                        "Connect your YouTube Music library, Likes & playlists",
                                    )
                                    .size(11.8)
                                    .color(theme::TEXT_SECONDARY),
                                );
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if icons::icon_button(
                                    ui,
                                    Icon::Close,
                                    28.0,
                                    13.0,
                                    theme::TEXT_SECONDARY,
                                    theme::TEXT_PRIMARY,
                                    None,
                                    "Close (Esc)",
                                )
                                .clicked()
                                {
                                    actions.push(UiAction::CloseAuthModal);
                                }
                            });
                        },
                    );

                    ui.add_space(10.0);

                    // 3-step instructions card (strictly wrapped inside modal_w)
                    let inner_card_w = (modal_w - 24.0).max(240.0);
                    Frame::new()
                        .fill(theme::BG_CHROME)
                        .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(11))
                        .show(ui, |ui| {
                            ui.set_min_width(inner_card_w);
                            ui.set_max_width(inner_card_w);
                            step_row(
                                ui,
                                "1",
                                "Open music.youtube.com in your browser while signed in.",
                                inner_card_w,
                            );
                            ui.add_space(5.0);
                            step_row(
                                ui,
                                "2",
                                "Press F12 → Network tab → filter \"youtubei\" → click any browse or next request.",
                                inner_card_w,
                            );
                            ui.add_space(5.0);
                            step_row(
                                ui,
                                "3",
                                "Right-click → Copy as cURL (or copy Cookie header) and paste below.",
                                inner_card_w,
                            );
                        });

                    ui.add_space(8.0);

                    // Local-only privacy notice
                    Frame::new()
                        .fill(Color32::from_rgb(0x14, 0x22, 0x1F))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x21, 0x45, 0x3C)))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(11, 7))
                        .show(ui, |ui| {
                            ui.set_min_width(inner_card_w);
                            ui.set_max_width(inner_card_w);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(
                                        "Local-only privacy: Browser profiles are never accessed. Session credentials stay on this device (0600) and are sent only to YouTube Music.",
                                    )
                                    .size(11.3)
                                    .color(Color32::from_rgb(0xA7, 0xE8, 0xD2)),
                                )
                                .wrap(),
                            );
                        });

                    ui.add_space(9.0);

                    // Paste box
                    ui.label(
                        RichText::new("Paste Copy as cURL, fetch, or Cookie header")
                            .size(12.2)
                            .strong()
                            .color(theme::TEXT_SECONDARY),
                    );
                    ui.add_space(4.0);

                    let paste_inner_w = (modal_w - 16.0).max(240.0);
                    Frame::new()
                        .fill(theme::BG_CANVAS)
                        .stroke(Stroke::new(1.0_f32, theme::BORDER_STRONG))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            ui.set_min_width(paste_inner_w);
                            ui.set_max_width(paste_inner_w);
                            ScrollArea::vertical()
                                .id_salt("auth_paste_scroll")
                                .max_height(64.0)
                                .show(ui, |ui| {
                                    ui.add_sized(
                                        vec2(paste_inner_w, 58.0),
                                        TextEdit::multiline(&mut app.auth_modal.input)
                                            .frame(false)
                                            .desired_rows(3)
                                            .font(egui::FontId::monospace(11.2))
                                            .hint_text(
                                                RichText::new(
                                                    "curl 'https://music.youtube.com/youtubei/v1/browse...' -H 'Cookie: SAPISID=...; __Secure-3PAPISID=...'",
                                                )
                                                .color(theme::TEXT_MUTED),
                                            ),
                                    );
                                });
                        });

                    // Inline status / error display
                    if let Some(err) = &app.auth_modal.error {
                        ui.add_space(7.0);
                        Frame::new()
                            .fill(Color32::from_rgb(0x2A, 0x16, 0x1A))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x66, 0x26, 0x33)))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(11, 6))
                            .show(ui, |ui| {
                                ui.set_min_width(inner_card_w);
                                ui.set_max_width(inner_card_w);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(err)
                                            .size(11.8)
                                            .color(theme::DANGER),
                                    )
                                    .wrap(),
                                );
                            });
                    }

                    ui.add_space(10.0);

                    // Footer actions (flush to modal_w)
                    ui.allocate_ui_with_layout(
                        vec2(modal_w, 34.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            if app.auth_modal.submitting {
                                ui.spinner();
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("Verifying session with YouTube Music…")
                                        .size(12.2)
                                        .color(theme::TEXT_SECONDARY),
                                );
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let connect_enabled = !app.auth_modal.submitting;
                                ui.add_enabled_ui(connect_enabled, |ui| {
                                    if theme::accent_pill_button(ui, "Connect Account").clicked() {
                                        actions.push(UiAction::SubmitSignIn(
                                            app.auth_modal.input.clone(),
                                        ));
                                    }
                                });
                                if theme::pill_button(ui, "Cancel", false).clicked() {
                                    actions.push(UiAction::CloseAuthModal);
                                }
                            });
                        },
                    );
                });
        });
}

fn step_row(ui: &mut Ui, num: &str, text: &str, max_w: f32) {
    let text_w = (max_w - 30.0).max(160.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
        ui.painter()
            .circle_filled(r.center(), 9.5, theme::ACCENT_SOFT);
        ui.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            num,
            egui::FontId::proportional(11.0),
            theme::ACCENT_HOVER,
        );
        ui.allocate_ui_with_layout(
            vec2(text_w, 0.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(text)
                            .size(12.4)
                            .color(theme::TEXT_PRIMARY),
                    )
                    .wrap(),
                );
            },
        );
    });
}

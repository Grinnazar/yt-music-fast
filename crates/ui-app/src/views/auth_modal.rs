use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, Frame, Id, Layout, Margin, Order, RichText,
    ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2, vec2,
};

use crate::anim;
use crate::app::{UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme::{self, AlbumPalette};

/// One-click temporary-browser Google Sign-In modal with collapsible manual Cookie/cURL fallback.
pub fn render(app: &mut YtMusicApp, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
    let screen = ctx.content_rect();
    let palette = app.palette();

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

    let modal_w = 496.0_f32.min((screen.width() - 48.0).max(360.0));
    egui::Area::new(Id::new("auth_modal_card"))
        .anchor(Align2::CENTER_CENTER, Vec2::new(0.0, -24.0))
        .order(Order::Foreground)
        .fade_in(false)
        .show(ctx, |ui| {
            Frame::new()
                .fill(palette.bg_surface)
                .stroke(Stroke::new(1.0_f32, palette.border_strong))
                .corner_radius(CornerRadius::same(16))
                .inner_margin(Margin::symmetric(22, 18))
                .show(ui, |ui| {
                    ui.set_min_width(modal_w);
                    ui.set_max_width(modal_w);

                    // Header
                    ui.allocate_ui_with_layout(
                        vec2(modal_w, 38.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            let (badge_r, _) =
                                ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
                            ui.painter()
                                .circle_filled(badge_r.center(), 16.0, palette.primary_soft);
                            icons::paint_icon(
                                ui.painter(),
                                egui::Rect::from_center_size(badge_r.center(), Vec2::splat(15.0)),
                                Icon::SignIn,
                                palette.primary_hover,
                            );
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(
                                    RichText::new("Sign in with Google")
                                        .size(18.0)
                                        .strong()
                                        .color(theme::TEXT_PRIMARY),
                                );
                                ui.label(
                                    RichText::new(
                                        "Sync your YouTube Music library, Liked Songs & playlists",
                                    )
                                    .size(12.0)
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

                    ui.add_space(14.0);

                    let inner_card_w = (modal_w - 28.0).max(240.0);

                    // Primary one-click browser sign-in card
                    if app.auth_modal.browser_signing_in {
                        render_browser_waiting_card(app, ui, &palette, inner_card_w, actions);
                        ui.add_space(10.0);
                    } else if !app.auth_modal.detected_browsers.is_empty() {
                        render_one_click_browser_card(app, ui, &palette, inner_card_w, actions);
                        ui.add_space(10.0);
                    }

                    // Local-only zero-snooping privacy guarantee
                    Frame::new()
                        .fill(Color32::from_rgb(0x13, 0x22, 0x1E))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x21, 0x45, 0x3C)))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_min_width(inner_card_w);
                            ui.set_max_width(inner_card_w);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(
                                        "Private by design: opens a temporary login window and wipes it right after sign-in. Your regular browser profiles and passwords are never touched. Session stays local on this device (0600).",
                                    )
                                    .size(11.4)
                                    .color(Color32::from_rgb(0xA7, 0xE8, 0xD2)),
                                )
                                .wrap(),
                            );
                        });

                    if let Some(err) = &app.auth_modal.error {
                        ui.add_space(9.0);
                        Frame::new()
                            .fill(Color32::from_rgb(0x2A, 0x16, 0x1A))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x66, 0x26, 0x33)))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(12, 7))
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

                    // Collapsible manual Cookie / cURL fallback (hidden while browser login active)
                    if !app.auth_modal.browser_signing_in {
                        ui.add_space(10.0);
                        render_manual_disclosure(app, ui, &palette, modal_w, inner_card_w, actions);
                    }
                });
        });
}

fn render_one_click_browser_card(
    app: &YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    inner_w: f32,
    actions: &mut Vec<UiAction>,
) {
    let browsers = &app.auth_modal.detected_browsers;
    let primary = &browsers[0];

    Frame::new()
        .fill(palette.bg_sidebar)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);

            // Big primary 1-click button
            let primary_label = format!("Continue in {}", primary.name);
            let btn_rect = ui.allocate_exact_size(vec2(inner_w, 42.0), Sense::click());
            let resp = btn_rect.1.on_hover_cursor(CursorIcon::PointingHand);
            let hover_t =
                anim::hover_t(ui.ctx(), resp.id.with("auth_primary_btn"), resp.hovered());
            let press_scale = anim::press_scale(
                ui.ctx(),
                resp.id.with("auth_primary_p"),
                resp.is_pointer_button_down_on(),
            );
            let fill = if resp.is_pointer_button_down_on() {
                palette.primary
            } else {
                palette.primary.lerp_to_gamma(palette.primary_hover, hover_t)
            };
            let draw_rect =
                egui::Rect::from_center_size(btn_rect.0.center(), btn_rect.0.size() * press_scale);
            ui.painter()
                .rect_filled(draw_rect, CornerRadius::same(21), fill);

            // Center icon + bold text
            let galley = ui.painter().layout_no_wrap(
                primary_label,
                egui::FontId::proportional(14.0),
                palette.on_primary,
            );
            let icon_sz = 15.0;
            let gap = 8.0;
            let total_w = icon_sz + gap + galley.size().x;
            let start_x = btn_rect.0.center().x - total_w * 0.5;
            let cy = btn_rect.0.center().y;
            icons::paint_icon(
                ui.painter(),
                egui::Rect::from_center_size(
                    egui::pos2(start_x + icon_sz * 0.5, cy),
                    Vec2::splat(icon_sz),
                ),
                Icon::SignIn,
                palette.on_primary,
            );
            ui.painter().galley(
                egui::pos2(start_x + icon_sz + gap, cy - galley.size().y * 0.5),
                galley,
                palette.on_primary,
            );

            if resp.clicked() && !app.auth_modal.submitting {
                actions.push(UiAction::StartBrowserSignIn(0));
            }

            ui.add_space(8.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Signs you in automatically as soon as you log in to Google — no DevTools or copying needed.",
                    )
                    .size(11.8)
                    .color(theme::TEXT_SECONDARY),
                )
                .wrap(),
            );

            if browsers.len() > 1 {
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    ui.label(
                        RichText::new("Or use:")
                            .size(11.6)
                            .color(theme::TEXT_MUTED),
                    );
                    for (idx, browser) in browsers.iter().enumerate().skip(1) {
                        if theme::pill_button(ui, palette, &browser.name, false).clicked()
                            && !app.auth_modal.submitting
                        {
                            actions.push(UiAction::StartBrowserSignIn(idx));
                        }
                    }
                });
            }
        });
}

fn render_browser_waiting_card(
    app: &YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    inner_w: f32,
    actions: &mut Vec<UiAction>,
) {
    let browser_name = app
        .auth_modal
        .active_browser_name
        .as_deref()
        .unwrap_or("your browser");

    Frame::new()
        .fill(palette.bg_sidebar)
        .stroke(Stroke::new(1.0_f32, palette.primary))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);

            ui.horizontal(|ui| {
                ui.spinner();
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("Waiting for Google sign-in in {browser_name}…"))
                        .size(13.8)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );
            });

            ui.add_space(8.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Finish signing in to YouTube Music in the browser window that just opened. It will close and connect automatically.",
                    )
                    .size(12.0)
                    .color(theme::TEXT_SECONDARY),
                )
                .wrap(),
            );

            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Tip: If Google says the browser isn't supported, click Cancel and try Firefox or manual paste.",
                    )
                    .size(11.3)
                    .color(theme::TEXT_MUTED),
                )
                .wrap(),
            );

            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::pill_button(ui, palette, "Cancel", false).clicked() {
                    actions.push(UiAction::CancelBrowserSignIn);
                }
            });
        });
}

fn render_manual_disclosure(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    modal_w: f32,
    inner_card_w: f32,
    actions: &mut Vec<UiAction>,
) {
    let chevron = if app.auth_modal.show_manual {
        Icon::ChevronUp
    } else {
        Icon::ChevronDown
    };
    let toggle_resp = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (ic_r, r1) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
            icons::paint_icon(ui.painter(), ic_r, chevron, theme::TEXT_SECONDARY);
            let r2 = ui.add(
                egui::Label::new(
                    RichText::new("Advanced: Paste Cookie / cURL manually")
                        .size(12.0)
                        .color(theme::TEXT_SECONDARY),
                )
                .sense(Sense::click()),
            );
            r1.union(r2)
        })
        .inner
        .on_hover_cursor(CursorIcon::PointingHand);

    if toggle_resp.clicked() {
        app.auth_modal.show_manual = !app.auth_modal.show_manual;
    }

    if !app.auth_modal.show_manual {
        return;
    }

    ui.add_space(8.0);
    Frame::new()
        .fill(palette.bg_sidebar)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_min_width(inner_card_w);
            ui.set_max_width(inner_card_w);
            step_row(
                ui,
                palette,
                "1",
                "Open music.youtube.com in your browser while signed in.",
                inner_card_w,
            );
            ui.add_space(4.0);
            step_row(
                ui,
                palette,
                "2",
                "Press F12 → Network → filter \"youtubei\" → right-click a browse request → Copy as cURL.",
                inner_card_w,
            );
        });

    ui.add_space(8.0);
    let paste_inner_w = (modal_w - 16.0).max(240.0);
    Frame::new()
        .fill(palette.bg_canvas)
        .stroke(Stroke::new(1.0_f32, palette.border_strong))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_min_width(paste_inner_w);
            ui.set_max_width(paste_inner_w);
            ScrollArea::vertical()
                .id_salt("auth_paste_scroll")
                .max_height(58.0)
                .show(ui, |ui| {
                    ui.add_sized(
                        vec2(paste_inner_w, 52.0),
                        TextEdit::multiline(&mut app.auth_modal.input)
                            .frame(false)
                            .desired_rows(3)
                            .font(egui::FontId::monospace(11.0))
                            .hint_text(
                                RichText::new(
                                    "curl 'https://music.youtube.com/youtubei/v1/browse...' -H 'Cookie: SAPISID=...'",
                                )
                                .color(theme::TEXT_MUTED),
                            ),
                    );
                });
        });

    ui.add_space(9.0);
    ui.allocate_ui_with_layout(
        vec2(modal_w, 34.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            if app.auth_modal.submitting {
                ui.spinner();
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Verifying session with YouTube Music…")
                        .size(12.0)
                        .color(theme::TEXT_SECONDARY),
                );
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let connect_enabled = !app.auth_modal.submitting;
                ui.add_enabled_ui(connect_enabled, |ui| {
                    if theme::accent_pill_button(ui, palette, "Connect Account").clicked() {
                        actions.push(UiAction::SubmitSignIn(app.auth_modal.input.clone()));
                    }
                });
                if theme::pill_button(ui, palette, "Cancel", false).clicked() {
                    actions.push(UiAction::CloseAuthModal);
                }
            });
        },
    );
}

fn step_row(ui: &mut Ui, palette: &AlbumPalette, num: &str, text: &str, max_w: f32) {
    let text_w = (max_w - 30.0).max(160.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (r, _) = ui.allocate_exact_size(Vec2::splat(19.0), Sense::hover());
        ui.painter()
            .circle_filled(r.center(), 9.0, palette.primary_soft);
        ui.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            num,
            egui::FontId::proportional(10.8),
            palette.primary_hover,
        );
        ui.allocate_ui_with_layout(
            vec2(text_w, 0.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(text)
                            .size(12.0)
                            .color(theme::TEXT_PRIMARY),
                    )
                    .wrap(),
                );
            },
        );
    });
}

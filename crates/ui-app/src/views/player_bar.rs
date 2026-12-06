use egui::{
    Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Rect, RichText, Sense, Stroke,
    Ui, Vec2, pos2, vec2,
};
use ytm_core::{LikeStatus, PlaybackStatus, RepeatMode, format_ms};

use crate::anim;
use crate::app::{NavTab, UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme::{self, AlbumPalette};
use crate::views;

/// Fixed bottom player bar with album-matched ambient tint, expandable scrub bar with floating
/// timestamp preview, clickable track artists, transport controls, Karaoke & Queue toggles,
/// and interactive volume slider with live `%` tooltip.
pub fn render(app: &mut YtMusicApp, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
    let palette = app.palette();

    egui::TopBottomPanel::bottom("bottom_player_bar")
        .exact_height(theme::PLAYER_BAR_HEIGHT)
        .resizable(false)
        .frame(Frame::new().fill(palette.bg_sidebar).inner_margin(Margin::ZERO))
        .show(ctx, |ui| {
            // Subtle ambient album-color wash along the top edge of the player bar
            let full_rect = ui.max_rect();
            let wash_rect = Rect::from_min_size(full_rect.min, vec2(full_rect.width(), 32.0));
            theme::paint_vertical_gradient(
                ui.painter(),
                wash_rect,
                palette.primary_alpha(26),
                Color32::TRANSPARENT,
            );

            // 1. Full-width top-edge interactive scrub bar
            render_scrub_bar(app, ui, &palette, actions);

            // 2. Three-column player controls row (never overflows at 125% / 150% zoom)
            let content_rect = ui.available_rect_before_wrap().shrink2(vec2(18.0, 2.0));
            let total_w = content_rect.width().max(300.0);
            let center_min = 224.0;
            let min_left = if total_w < 680.0 { 176.0 } else { 210.0 };
            let min_right = if total_w < 680.0 { 182.0 } else { 215.0 };
            let mut left_w = (total_w * 0.33).clamp(min_left, 380.0);
            let mut right_w = (total_w * 0.28).clamp(min_right, 330.0);
            let max_sides = (total_w - center_min).max(160.0);
            if left_w + right_w > max_sides {
                let scale = max_sides / (left_w + right_w);
                left_w *= scale;
                right_w *= scale;
            }
            let center_w = (total_w - left_w - right_w).max(0.0);

            let left_rect =
                Rect::from_min_size(content_rect.min, vec2(left_w, content_rect.height()));
            let center_rect = Rect::from_min_size(
                pos2(left_rect.max.x, content_rect.min.y),
                vec2(center_w, content_rect.height()),
            );
            let right_rect = Rect::from_min_size(
                pos2(center_rect.max.x, content_rect.min.y),
                vec2(right_w, content_rect.height()),
            );

            let mut left_ui = ui.new_child(egui::UiBuilder::new().max_rect(left_rect));
            render_left_track_cluster(app, &mut left_ui, &palette, actions);

            let mut center_ui = ui.new_child(egui::UiBuilder::new().max_rect(center_rect));
            render_center_transport(app, &mut center_ui, &palette, actions);

            let mut right_ui = ui.new_child(egui::UiBuilder::new().max_rect(right_rect));
            render_right_tools(app, &mut right_ui, &palette, actions);
        });
}

fn render_scrub_bar(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    let w = ui.available_width();
    let hit_h = 12.0;
    let (hit_rect, response) = ui.allocate_exact_size(vec2(w, hit_h), Sense::click_and_drag());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    let dur_ms = app.snapshot.duration_ms;
    let pos_ms_f64 = app.effective_position_ms_f64();
    let pos_ms = pos_ms_f64.round().max(0.0) as u64;
    let is_playing = matches!(app.snapshot.status, PlaybackStatus::Playing);
    let forced_hover = app.demo_scrub_hover && !app.auth_modal.open;
    let hovered = response.hovered() || response.dragged() || forced_hover;

    if dur_ms > 0 {
        if let Some(pointer_pos) = response.interact_pointer_pos() {
            let frac =
                ((pointer_pos.x - hit_rect.min.x) / hit_rect.width().max(1.0)).clamp(0.0, 1.0);
            let target_ms = (frac as f64 * dur_ms as f64).round() as u64;
            if response.dragged() {
                app.scrub_dragging_ms = Some(target_ms);
            } else if response.drag_stopped() || response.clicked() {
                app.scrub_dragging_ms = None;
                actions.push(UiAction::SeekMs(target_ms));
            }
        } else if response.drag_stopped() {
            if let Some(ms) = app.scrub_dragging_ms.take() {
                actions.push(UiAction::SeekMs(ms));
            }
        }
    }

    if ui.is_rect_visible(hit_rect) {
        // Smooth 3px -> 6px height expansion on hover / drag (gated on animations_enabled)
        let hover_t = if forced_hover {
            1.0
        } else {
            anim::hover_t_with_duration(ui.ctx(), response.id.with("scrub_h"), hovered, 0.14)
        };
        let drag_t =
            anim::active_t_with_duration(ui.ctx(), response.id.with("scrub_d"), response.dragged(), 0.10);
        let bar_h = 3.0 + hover_t * 3.0;
        let bar_rect = Rect::from_min_size(hit_rect.min, vec2(hit_rect.width(), bar_h));
        let painter = ui.painter();

        // Rail background
        painter.rect_filled(bar_rect, CornerRadius::ZERO, palette.border_subtle);

        let progress = if dur_ms > 0 {
            (pos_ms_f64 / dur_ms as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };

        // Buffered progress tint
        if dur_ms > 0 && app.snapshot.buffered_bytes > 0 {
            let est_total_bytes = ((dur_ms as f32 / 1000.0) * 16_384.0).max(1.0);
            let buf_frac = (progress + (app.snapshot.buffered_bytes as f32 / est_total_bytes))
                .clamp(progress, 1.0);
            let buf_rect =
                Rect::from_min_size(bar_rect.min, vec2(bar_rect.width() * buf_frac, bar_h));
            painter.rect_filled(buf_rect, CornerRadius::ZERO, palette.border_strong);
        }

        // Dynamic album-accent played progress bar (glides smoothly at ~42fps when focused)
        let fill_w = bar_rect.width() * progress;
        if fill_w > 0.0 {
            let played_rect = Rect::from_min_size(bar_rect.min, vec2(fill_w, bar_h));
            painter.rect_filled(
                played_rect,
                CornerRadius::ZERO,
                theme::blend_rgb(palette.primary, palette.primary_hover, hover_t * 0.5),
            );
        }

        // Paint playhead dot, expanding hover/drag thumb, and fading timestamp preview on
        // Foreground layer so they are never clipped by the bottom panel's top edge.
        if dur_ms > 0 {
            let overlay = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("player_bar_scrub_overlay"),
            ));

            // Restrained breathing playhead tip while playing & focused (still when paused/unfocused)
            let breath = anim::playing_breath(ui.ctx(), response.id.with("scrub_breath"), is_playing);
            if hover_t < 0.35 && fill_w > 1.0 && breath > 0.01 {
                let fade = 1.0 - (hover_t / 0.35);
                let dot_x = (bar_rect.min.x + fill_w).clamp(bar_rect.left() + 2.0, bar_rect.right() - 2.0);
                let dot_center = pos2(dot_x, bar_rect.center().y);
                let halo_a = ((22.0 + breath * 34.0) * fade).round() as u8;
                let core_a = ((150.0 + breath * 85.0) * fade).round() as u8;
                overlay.circle_filled(dot_center, 4.2 + breath * 1.4, palette.primary_alpha(halo_a));
                overlay.circle_filled(dot_center, 2.3 + breath * 0.4, theme::with_alpha(palette.primary_hover, core_a));
            }

            if hover_t > 0.015 || hovered {
                let r = ((6.2 + drag_t * 1.0) * hover_t).max(0.5);
                let thumb_x =
                    (bar_rect.min.x + fill_w).clamp(bar_rect.left() + r, bar_rect.right() - r);
                let thumb_center = pos2(thumb_x, bar_rect.center().y);

                if hover_t > 0.02 {
                    let halo_a = (hover_t * (88.0 + drag_t * 32.0)).round() as u8;
                    overlay.circle_filled(
                        thumb_center,
                        r + 4.0 + drag_t * 1.5,
                        palette.primary_alpha(halo_a),
                    );
                    overlay.circle_filled(thumb_center, r, palette.primary);
                    overlay.circle_filled(thumb_center, (r * 0.62).max(1.5), Color32::WHITE);
                }

                // Smoothly fading floating timestamp preview pill above the scrub bar
                let tip_mem_id = response.id.with("scrub_tip_mem");
                let tip_state = if hovered {
                    let pointer_x = ui
                        .input(|i| i.pointer.hover_pos())
                        .filter(|p| hit_rect.expand(4.0).contains(*p))
                        .map(|p| p.x);
                    let (px, pms) = if let Some(px) = pointer_x {
                        let hover_frac = ((px - bar_rect.min.x) / bar_rect.width().max(1.0))
                            .clamp(0.0, 1.0);
                        let hover_ms = (hover_frac as f64 * dur_ms as f64).round() as u64;
                        (px, hover_ms)
                    } else {
                        (thumb_center.x, pos_ms)
                    };
                    ui.ctx().data_mut(|d| d.insert_temp(tip_mem_id, (px, pms)));
                    Some((px, pms))
                } else {
                    ui.ctx().data(|d| d.get_temp::<(f32, u64)>(tip_mem_id))
                };

                if let Some((preview_x, preview_ms)) = tip_state {
                    let tip_alpha = hover_t.clamp(0.0, 1.0);
                    if tip_alpha > 0.02 {
                        let tip_text = format_ms(preview_ms);
                        let tip_x =
                            preview_x.clamp(bar_rect.left() + 30.0, bar_rect.right() - 30.0);
                        let slide_y = (1.0 - tip_alpha) * 3.0;
                        let tip_rect = Rect::from_center_size(
                            pos2(tip_x, thumb_center.y - 24.0 + slide_y),
                            vec2(52.0, 22.0),
                        );
                        let a_u8 = (tip_alpha * 255.0).round() as u8;
                        overlay.rect_filled(
                            tip_rect,
                            CornerRadius::same(7),
                            theme::with_alpha(palette.bg_hover, a_u8),
                        );
                        overlay.rect_stroke(
                            tip_rect,
                            CornerRadius::same(7),
                            Stroke::new(1.0_f32, theme::with_alpha(palette.primary, a_u8)),
                            egui::StrokeKind::Inside,
                        );
                        overlay.text(
                            tip_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            tip_text,
                            egui::FontId::monospace(11.0),
                            theme::with_alpha(theme::TEXT_PRIMARY, a_u8),
                        );
                    }
                }
            }
        }
    }
}

fn render_left_track_cluster(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    let Some(track) = app.snapshot.current_track.clone() else {
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let (art_rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
            icons::paint_art_placeholder(ui.painter(), art_rect, CornerRadius::same(8), "idle");
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.add_space(8.0);
                ui.label(
                    RichText::new("No track playing")
                        .size(13.0)
                        .strong()
                        .color(theme::TEXT_SECONDARY),
                );
                ui.label(
                    RichText::new("Choose a song from Discover or Search")
                        .size(11.5)
                        .color(theme::TEXT_MUTED),
                );
            });
        });
        return;
    };

    let is_playing = matches!(app.snapshot.status, PlaybackStatus::Playing);

    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        // Clickable 50x50 album artwork toggles Karaoke!
        let (art_rect, art_resp) = ui.allocate_exact_size(Vec2::splat(50.0), Sense::click());
        let art_resp = art_resp
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Toggle Karaoke Lyrics");

        // Restrained ~4.2s breathing accent halo/border while playing & focused (still when paused/unfocused)
        let breath = anim::playing_breath(ui.ctx(), art_resp.id.with("art_breath"), is_playing);
        let art_hover_t = anim::hover_t(ui.ctx(), art_resp.id.with("art_h"), art_resp.hovered());
        let halo_alpha = (22.0 + breath * 26.0 + art_hover_t * 18.0).round() as u8;
        ui.painter().rect_filled(
            art_rect.expand(1.5 + breath * 0.8),
            CornerRadius::same(10),
            palette.primary_alpha(halo_alpha),
        );
        app.art_cache.paint_thumbnail(
            ui,
            art_rect,
            track.thumbnail_url.as_deref(),
            CornerRadius::same(8),
            &track.video_id,
        );
        let border_alpha = (38.0 + breath * 76.0 + art_hover_t * 50.0).min(180.0).round() as u8;
        ui.painter().rect_stroke(
            art_rect,
            CornerRadius::same(8),
            Stroke::new(1.0_f32, palette.primary_alpha(border_alpha)),
            egui::StrokeKind::Inside,
        );

        if art_hover_t > 0.02 {
            ui.painter().rect_filled(
                art_rect,
                CornerRadius::same(8),
                Color32::from_black_alpha((art_hover_t * 150.0).round() as u8),
            );
            let ir = Rect::from_center_size(
                art_rect.center(),
                Vec2::splat(18.0 + art_hover_t * 2.0),
            );
            icons::paint_icon(
                ui.painter(),
                ir,
                Icon::Microphone,
                Color32::from_white_alpha((art_hover_t * 255.0).round() as u8),
            );
        }
        if art_resp.clicked() {
            actions.push(UiAction::ToggleKaraokePanel);
        }

        ui.add_space(10.0);

        // Title (+ compact inline playing equalizer bars) + Clickable Artists (flex width)
        let text_w = (ui.available_width() - 80.0).max(56.0);
        ui.allocate_ui_with_layout(
            vec2(text_w, 46.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (eq_slot, _) = ui.allocate_exact_size(vec2(12.0, 14.0), Sense::hover());
                    let eq_rect = Rect::from_center_size(
                        pos2(eq_slot.center().x, eq_slot.center().y + 0.5),
                        vec2(12.0, 12.0),
                    );
                    let eq_color = if is_playing {
                        palette.primary
                    } else {
                        theme::TEXT_MUTED
                    };
                    anim::paint_playing_eq(ui, eq_rect, eq_color, is_playing, "player_bar_eq");
                    ui.add(
                        egui::Label::new(
                            RichText::new(&track.title)
                                .size(13.5)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        )
                        .truncate(),
                    );
                });
                let links = track.artist_links();
                views::clickable_artists_line(
                    ui,
                    palette,
                    &links,
                    12.0,
                    theme::TEXT_SECONDARY,
                    actions,
                );
            },
        );

        // Instant Like (with crisp one-shot pulse on toggle to Liked) / Dislike controls
        let liked = track.like_status == LikeStatus::Liked;
        if icons::like_icon_button(
            ui,
            if liked {
                Icon::ThumbsUpFilled
            } else {
                Icon::ThumbsUp
            },
            28.0,
            15.0,
            if liked {
                palette.primary
            } else {
                theme::TEXT_SECONDARY
            },
            palette.primary_hover,
            None,
            if liked { "Remove Like" } else { "Like song" },
            &track.video_id,
        )
        .clicked()
        {
            actions.push(UiAction::RateTrack {
                video_id: track.video_id.clone(),
                target: LikeStatus::Liked,
            });
        }

        let disliked = track.like_status == LikeStatus::Disliked;
        if icons::icon_button(
            ui,
            if disliked {
                Icon::ThumbsDownFilled
            } else {
                Icon::ThumbsDown
            },
            28.0,
            15.0,
            if disliked {
                palette.primary
            } else {
                theme::TEXT_SECONDARY
            },
            theme::TEXT_PRIMARY,
            None,
            if disliked {
                "Remove Dislike"
            } else {
                "Dislike song"
            },
        )
        .clicked()
        {
            actions.push(UiAction::RateTrack {
                video_id: track.video_id.clone(),
                target: LikeStatus::Disliked,
            });
        }
    });
}

fn render_center_transport(
    app: &YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    let is_playing = matches!(app.snapshot.status, PlaybackStatus::Playing);
    let is_buffering = matches!(app.snapshot.status, PlaybackStatus::Buffering);
    let pos_ms = app.effective_position_ms();
    let dur_ms = app.snapshot.duration_ms;

    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.allocate_ui_with_layout(
            vec2(228.0, 42.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;

                // Shuffle
                let shuf_t =
                    anim::toggle_t(ui.ctx(), ui.id().with("pb_shuf_t"), app.snapshot.shuffle);
                let shuf_color = theme::lerp_rgba(theme::TEXT_SECONDARY, palette.primary, shuf_t);
                let shuf_bg = (shuf_t > 0.01)
                    .then(|| theme::with_alpha(palette.primary_soft, (shuf_t * 255.0).round() as u8));
                if icons::icon_button(
                    ui,
                    Icon::Shuffle,
                    30.0,
                    15.0,
                    shuf_color,
                    theme::TEXT_PRIMARY,
                    shuf_bg,
                    if app.snapshot.shuffle {
                        "Shuffle: On"
                    } else {
                        "Shuffle: Off"
                    },
                )
                .clicked()
                {
                    actions.push(UiAction::ToggleShuffle);
                }

                // Prev
                if icons::icon_button(
                    ui,
                    Icon::Prev,
                    32.0,
                    16.0,
                    theme::TEXT_PRIMARY,
                    Color32::WHITE,
                    None,
                    "Previous",
                )
                .clicked()
                {
                    actions.push(UiAction::PrevTrack);
                }

                // Primary Play / Pause circle tinted by active album art
                if icons::play_circle_button(ui, palette, is_playing, is_buffering, 40.0).clicked()
                {
                    actions.push(UiAction::TogglePlayPause);
                }

                // Next
                if icons::icon_button(
                    ui,
                    Icon::Next,
                    32.0,
                    16.0,
                    theme::TEXT_PRIMARY,
                    Color32::WHITE,
                    None,
                    "Next",
                )
                .clicked()
                {
                    actions.push(UiAction::NextTrack);
                }

                // Repeat
                let (rep_icon, rep_tip) = match app.snapshot.repeat {
                    RepeatMode::Off => (Icon::Repeat, "Repeat: Off"),
                    RepeatMode::All => (Icon::Repeat, "Repeat: All"),
                    RepeatMode::One => (Icon::RepeatOne, "Repeat: One"),
                };
                let rep_active = app.snapshot.repeat != RepeatMode::Off;
                let rep_t = anim::toggle_t(ui.ctx(), ui.id().with("pb_rep_t"), rep_active);
                let rep_bg = (rep_t > 0.01)
                    .then(|| theme::with_alpha(palette.primary_soft, (rep_t * 255.0).round() as u8));
                if icons::icon_button(
                    ui,
                    rep_icon,
                    30.0,
                    15.0,
                    theme::lerp_rgba(theme::TEXT_SECONDARY, palette.primary, rep_t),
                    theme::TEXT_PRIMARY,
                    rep_bg,
                    rep_tip,
                )
                .clicked()
                {
                    actions.push(UiAction::CycleRepeat);
                }
            },
        );

        let time_text = if dur_ms > 0 {
            format!("{} / {}", format_ms(pos_ms), format_ms(dur_ms))
        } else {
            "0:00 / --:--".to_owned()
        };
        ui.label(
            RichText::new(time_text)
                .size(11.5)
                .monospace()
                .color(theme::TEXT_MUTED),
        );
    });
}

fn render_right_tools(
    app: &YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;

        // Custom interactive volume slider with expanding thumb & live `%` tooltip
        let vol = if app.snapshot.muted {
            0.0
        } else {
            app.snapshot.volume
        };
        if let Some(new_vol) = render_volume_slider(ui, palette, vol) {
            actions.push(UiAction::SetVolume(new_vol));
        }

        // Mute / Volume icon button
        let vol_icon = if app.snapshot.muted || app.snapshot.volume <= 0.005 {
            Icon::VolumeMute
        } else if app.snapshot.volume < 0.45 {
            Icon::VolumeLow
        } else {
            Icon::VolumeHigh
        };
        if icons::icon_button(
            ui,
            vol_icon,
            30.0,
            16.0,
            theme::TEXT_SECONDARY,
            theme::TEXT_PRIMARY,
            None,
            if app.snapshot.muted { "Unmute" } else { "Mute" },
        )
        .clicked()
        {
            actions.push(UiAction::ToggleMute);
        }

        // Queue drawer toggle
        let queue_open = app.show_queue_drawer;
        let queue_t = anim::toggle_t(ui.ctx(), ui.id().with("pb_queue_t"), queue_open);
        let queue_bg = (queue_t > 0.01)
            .then(|| theme::with_alpha(palette.primary_soft, (queue_t * 255.0).round() as u8));
        if icons::icon_button(
            ui,
            Icon::Queue,
            32.0,
            16.0,
            theme::lerp_rgba(theme::TEXT_SECONDARY, palette.primary, queue_t),
            theme::TEXT_PRIMARY,
            queue_bg,
            "Up Next Queue (Q)",
        )
        .clicked()
        {
            actions.push(UiAction::ToggleQueueDrawer);
        }

        // Karaoke lyrics toggle
        let karaoke_open = app.active_tab == NavTab::Karaoke || app.show_karaoke_panel;
        let karaoke_t = anim::toggle_t(ui.ctx(), ui.id().with("pb_karaoke_t"), karaoke_open);
        let karaoke_bg = (karaoke_t > 0.01)
            .then(|| theme::with_alpha(palette.primary_soft, (karaoke_t * 255.0).round() as u8));
        if icons::icon_button(
            ui,
            Icon::Microphone,
            32.0,
            16.0,
            theme::lerp_rgba(theme::TEXT_SECONDARY, palette.primary, karaoke_t),
            theme::TEXT_PRIMARY,
            karaoke_bg,
            "Karaoke Lyrics (L)",
        )
        .clicked()
        {
            actions.push(UiAction::ToggleKaraokePanel);
        }
    });
}

fn render_volume_slider(ui: &mut Ui, palette: &AlbumPalette, value: f32) -> Option<f32> {
    // Leaves room for Mute (30) + Queue (32) + Karaoke (32) + 3×8px spacing = 118px.
    let slider_w = (ui.available_width() - 118.0).clamp(64.0, 96.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(slider_w, 24.0), Sense::click_and_drag());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

    let mut changed = None;
    if (resp.clicked() || resp.dragged()) && rect.width() > 0.0 {
        if let Some(pos) = resp.interact_pointer_pos() {
            let v = ((pos.x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
            changed = Some(v);
        }
    }

    let display = changed.unwrap_or(value).clamp(0.0, 1.0);
    let active = resp.hovered() || resp.dragged();

    if ui.is_rect_visible(rect) {
        let hover_t = anim::hover_t_with_duration(ui.ctx(), resp.id.with("vol_hover"), active, 0.13);
        let drag_t =
            anim::active_t_with_duration(ui.ctx(), resp.id.with("vol_drag"), resp.dragged(), 0.10);
        let track_h = 4.0 + hover_t * 1.5;
        let track = Rect::from_center_size(rect.center(), vec2(slider_w, track_h));
        let cr = CornerRadius::same((track_h * 0.5).round() as u8);

        ui.painter().rect_filled(track, cr, palette.border_strong);

        let fill_w = slider_w * display;
        let fill_rect = Rect::from_min_size(track.min, vec2(fill_w, track_h));
        let fill_color = theme::blend_rgb(theme::TEXT_PRIMARY, palette.primary, hover_t);
        ui.painter().rect_filled(fill_rect, cr, fill_color);

        if hover_t > 0.02 {
            let thumb_pos = pos2(track.min.x + fill_w, track.center().y);
            let r = (5.8 + drag_t * 0.9) * hover_t;
            ui.painter().circle_filled(
                thumb_pos,
                r + 2.8 + drag_t * 1.2,
                palette.primary_alpha((hover_t * (72.0 + drag_t * 32.0)).round() as u8),
            );
            ui.painter().circle_filled(thumb_pos, r, Color32::WHITE);
            ui.painter()
                .circle_stroke(thumb_pos, r, Stroke::new(1.6_f32, palette.primary));

            // Smoothly fading live `%` tooltip directly above thumb on hover/drag
            let tip_alpha = hover_t.clamp(0.0, 1.0);
            let a_u8 = (tip_alpha * 255.0).round() as u8;
            let pct = (display * 100.0).round() as u32;
            let tip_x = (track.min.x + fill_w).clamp(track.min.x + 18.0, track.max.x - 18.0);
            let slide_y = (1.0 - tip_alpha) * 2.5;
            let tip_rect = Rect::from_center_size(
                pos2(tip_x, track.min.y - 18.0 + slide_y),
                vec2(42.0, 20.0),
            );
            let overlay = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Tooltip,
                egui::Id::new("volume_hover_tip"),
            ));
            overlay.rect_filled(
                tip_rect,
                CornerRadius::same(6),
                theme::with_alpha(palette.bg_hover, a_u8),
            );
            overlay.rect_stroke(
                tip_rect,
                CornerRadius::same(6),
                Stroke::new(1.0_f32, theme::with_alpha(palette.primary, a_u8)),
                egui::StrokeKind::Inside,
            );
            overlay.text(
                tip_rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("{pct}%"),
                egui::FontId::monospace(10.8),
                theme::with_alpha(theme::TEXT_PRIMARY, a_u8),
            );
        }
    }

    changed
}

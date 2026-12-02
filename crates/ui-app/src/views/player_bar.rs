use egui::{
    Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Rect, RichText, Sense, Stroke,
    Ui, Vec2, pos2, vec2,
};
use ytm_core::{LikeStatus, PlaybackStatus, RepeatMode, format_ms};

use crate::app::{NavTab, UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme;

/// Fixed bottom player bar with top-edge interactive scrub bar, track info + Like/Dislike,
/// transport controls, Karaoke & Queue toggles, and mute/volume slider.
pub fn render(app: &mut YtMusicApp, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
    egui::TopBottomPanel::bottom("bottom_player_bar")
        .exact_height(theme::PLAYER_BAR_HEIGHT)
        .resizable(false)
        .frame(Frame::new().fill(theme::BG_CHROME).inner_margin(Margin::ZERO))
        .show(ctx, |ui| {
            // 1. Full-width top-edge interactive scrub bar
            render_scrub_bar(app, ui, actions);

            // 2. Three-column player controls row
            let content_rect = ui.available_rect_before_wrap().shrink2(vec2(18.0, 2.0));
            let total_w = content_rect.width().max(300.0);
            let left_w = (total_w * 0.32).clamp(200.0, 360.0);
            let right_w = (total_w * 0.28).clamp(210.0, 320.0);
            let center_w = (total_w - left_w - right_w).max(220.0);

            let left_rect = Rect::from_min_size(content_rect.min, vec2(left_w, content_rect.height()));
            let center_rect = Rect::from_min_size(
                pos2(left_rect.max.x, content_rect.min.y),
                vec2(center_w, content_rect.height()),
            );
            let right_rect = Rect::from_min_size(
                pos2(center_rect.max.x, content_rect.min.y),
                vec2(right_w, content_rect.height()),
            );

            let mut left_ui = ui.new_child(egui::UiBuilder::new().max_rect(left_rect));
            render_left_track_cluster(app, &mut left_ui, actions);

            let mut center_ui = ui.new_child(egui::UiBuilder::new().max_rect(center_rect));
            render_center_transport(app, &mut center_ui, actions);

            let mut right_ui = ui.new_child(egui::UiBuilder::new().max_rect(right_rect));
            render_right_tools(app, &mut right_ui, actions);
        });
}

fn render_scrub_bar(app: &mut YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    let w = ui.available_width();
    let hit_h = 10.0;
    let (hit_rect, response) = ui.allocate_exact_size(vec2(w, hit_h), Sense::click_and_drag());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    let dur_ms = app.snapshot.duration_ms;
    let pos_ms = app.effective_position_ms();
    let hovered = response.hovered() || response.dragged();

    // Update drag / click seek
    if dur_ms > 0 {
        if let Some(pointer_pos) = response.interact_pointer_pos() {
            let frac = ((pointer_pos.x - hit_rect.min.x) / hit_rect.width().max(1.0)).clamp(0.0, 1.0);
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
        let bar_h = if hovered { 4.5 } else { 3.0 };
        let bar_rect = Rect::from_min_size(hit_rect.min, vec2(hit_rect.width(), bar_h));
        let painter = ui.painter();

        // Rail background
        painter.rect_filled(bar_rect, CornerRadius::ZERO, theme::BORDER_SUBTLE);

        let progress = if dur_ms > 0 {
            (pos_ms as f32 / dur_ms as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };

        // Buffered progress tint (estimate based on ~16 KB/s for 128k AAC stream)
        if dur_ms > 0 && app.snapshot.buffered_bytes > 0 {
            let est_total_bytes = ((dur_ms as f32 / 1000.0) * 16_384.0).max(1.0);
            let buf_frac = (progress + (app.snapshot.buffered_bytes as f32 / est_total_bytes))
                .clamp(progress, 1.0);
            let buf_rect =
                Rect::from_min_size(bar_rect.min, vec2(bar_rect.width() * buf_frac, bar_h));
            painter.rect_filled(
                buf_rect,
                CornerRadius::ZERO,
                Color32::from_rgb(0x39, 0x3F, 0x52),
            );
        }

        // Played crimson-coral progress
        let fill_w = bar_rect.width() * progress;
        if fill_w > 0.0 {
            let played_rect = Rect::from_min_size(bar_rect.min, vec2(fill_w, bar_h));
            painter.rect_filled(played_rect, CornerRadius::ZERO, theme::ACCENT);
        }

        // Scrub handle dot & floating timestamp preview on hover/drag
        if hovered && dur_ms > 0 {
            let knob_x = bar_rect.min.x + fill_w;
            painter.circle_filled(pos2(knob_x, bar_rect.center().y), 6.0, Color32::WHITE);
            painter.circle_stroke(
                pos2(knob_x, bar_rect.center().y),
                6.0,
                Stroke::new(2.0_f32, theme::ACCENT),
            );

            if let Some(hover_pos) = ui.input(|i| i.pointer.hover_pos()) {
                let hover_frac = ((hover_pos.x - bar_rect.min.x) / bar_rect.width().max(1.0))
                    .clamp(0.0, 1.0);
                let hover_ms = (hover_frac as f64 * dur_ms as f64).round() as u64;
                let tip_text = format_ms(hover_ms);
                let tip_x = hover_pos.x.clamp(bar_rect.min.x + 28.0, bar_rect.max.x - 28.0);
                let tip_rect = Rect::from_center_size(pos2(tip_x, bar_rect.min.y - 16.0), vec2(48.0, 20.0));
                let overlay = ui.ctx().layer_painter(egui::LayerId::new(
                    egui::Order::Tooltip,
                    egui::Id::new("scrub_hover_tip"),
                ));
                overlay.rect_filled(tip_rect, CornerRadius::same(5), theme::BG_ELEVATED);
                overlay.rect_stroke(
                    tip_rect,
                    CornerRadius::same(5),
                    Stroke::new(1.0_f32, theme::BORDER_STRONG),
                    egui::StrokeKind::Inside,
                );
                overlay.text(
                    tip_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    tip_text,
                    egui::FontId::monospace(11.0),
                    theme::TEXT_PRIMARY,
                );
            }
        }
    }
}

fn render_left_track_cluster(app: &mut YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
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

    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        // Clickable 50x50 album artwork toggles Karaoke!
        let (art_rect, art_resp) = ui.allocate_exact_size(Vec2::splat(50.0), Sense::click());
        let art_resp = art_resp
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Toggle Karaoke Lyrics");

        app.art_cache.paint_thumbnail(
            ui,
            art_rect,
            track.thumbnail_url.as_deref(),
            CornerRadius::same(8),
            &track.video_id,
        );
        if art_resp.hovered() {
            ui.painter().rect_filled(
                art_rect,
                CornerRadius::same(8),
                Color32::from_black_alpha(145),
            );
            let ir = Rect::from_center_size(art_rect.center(), Vec2::splat(20.0));
            icons::paint_icon(ui.painter(), ir, Icon::Microphone, Color32::WHITE);
        }
        if art_resp.clicked() {
            actions.push(UiAction::ToggleKaraokePanel);
        }

        ui.add_space(8.0);

        // Title + Artist (flex width)
        let text_w = (ui.available_width() - 72.0).max(70.0);
        ui.allocate_ui_with_layout(
            vec2(text_w, 46.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(
                    egui::Label::new(
                        RichText::new(&track.title)
                            .size(13.5)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    )
                    .truncate(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(track.artists_display())
                            .size(12.0)
                            .color(theme::TEXT_SECONDARY),
                    )
                    .truncate(),
                );
            },
        );

        // Instant Like / Dislike controls
        let liked = track.like_status == LikeStatus::Liked;
        if icons::icon_button(
            ui,
            if liked {
                Icon::ThumbsUpFilled
            } else {
                Icon::ThumbsUp
            },
            28.0,
            15.0,
            if liked {
                theme::ACCENT
            } else {
                theme::TEXT_SECONDARY
            },
            theme::ACCENT_HOVER,
            None,
            if liked { "Remove Like" } else { "Like song" },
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
                theme::ACCENT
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

fn render_center_transport(app: &YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    let is_playing = matches!(app.snapshot.status, PlaybackStatus::Playing);
    let is_buffering = matches!(app.snapshot.status, PlaybackStatus::Buffering);
    let pos_ms = app.effective_position_ms();
    let dur_ms = app.snapshot.duration_ms;

    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        // Centered transport row
        ui.allocate_ui_with_layout(
            vec2(224.0, 40.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;

                // Shuffle
                let shuf_color = if app.snapshot.shuffle {
                    theme::ACCENT
                } else {
                    theme::TEXT_SECONDARY
                };
                if icons::icon_button(
                    ui,
                    Icon::Shuffle,
                    30.0,
                    15.0,
                    shuf_color,
                    theme::TEXT_PRIMARY,
                    if app.snapshot.shuffle {
                        Some(theme::ACCENT_SOFT)
                    } else {
                        None
                    },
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

                // Play / Pause circle
                if icons::play_circle_button(ui, is_playing, is_buffering, 38.0).clicked() {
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
                if icons::icon_button(
                    ui,
                    rep_icon,
                    30.0,
                    15.0,
                    if rep_active {
                        theme::ACCENT
                    } else {
                        theme::TEXT_SECONDARY
                    },
                    theme::TEXT_PRIMARY,
                    if rep_active {
                        Some(theme::ACCENT_SOFT)
                    } else {
                        None
                    },
                    rep_tip,
                )
                .clicked()
                {
                    actions.push(UiAction::CycleRepeat);
                }
            },
        );

        // Crisp tabular timestamp readout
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

fn render_right_tools(app: &YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;

        // Custom sleek volume slider
        let vol = if app.snapshot.muted {
            0.0
        } else {
            app.snapshot.volume
        };
        if let Some(new_vol) = render_volume_slider(ui, vol) {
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
        if icons::icon_button(
            ui,
            Icon::Queue,
            32.0,
            16.0,
            if queue_open {
                theme::ACCENT
            } else {
                theme::TEXT_SECONDARY
            },
            theme::TEXT_PRIMARY,
            if queue_open {
                Some(theme::ACCENT_SOFT)
            } else {
                None
            },
            "Up Next Queue (Q)",
        )
        .clicked()
        {
            actions.push(UiAction::ToggleQueueDrawer);
        }

        // Karaoke lyrics toggle
        let karaoke_open = app.active_tab == NavTab::Karaoke || app.show_karaoke_panel;
        if icons::icon_button(
            ui,
            Icon::Microphone,
            32.0,
            16.0,
            if karaoke_open {
                theme::ACCENT
            } else {
                theme::TEXT_SECONDARY
            },
            theme::TEXT_PRIMARY,
            if karaoke_open {
                Some(theme::ACCENT_SOFT)
            } else {
                None
            },
            "Karaoke Lyrics (L)",
        )
        .clicked()
        {
            actions.push(UiAction::ToggleKaraokePanel);
        }
    });
}

fn render_volume_slider(ui: &mut Ui, value: f32) -> Option<f32> {
    let slider_w = 92.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(slider_w, 22.0), Sense::click_and_drag());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

    let mut changed = None;
    if (resp.clicked() || resp.dragged()) && rect.width() > 0.0 {
        if let Some(pos) = resp.interact_pointer_pos() {
            let v = ((pos.x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
            changed = Some(v);
        }
    }

    let display = changed.unwrap_or(value).clamp(0.0, 1.0);
    if ui.is_rect_visible(rect) {
        let track_h = 4.0;
        let track = Rect::from_center_size(rect.center(), vec2(slider_w, track_h));
        ui.painter()
            .rect_filled(track, CornerRadius::same(2), theme::BORDER_STRONG);

        let fill_w = slider_w * display;
        let fill_rect = Rect::from_min_size(track.min, vec2(fill_w, track_h));
        ui.painter().rect_filled(
            fill_rect,
            CornerRadius::same(2),
            if resp.hovered() || resp.dragged() {
                theme::ACCENT
            } else {
                theme::TEXT_PRIMARY
            },
        );

        if resp.hovered() || resp.dragged() {
            ui.painter()
                .circle_filled(pos2(track.min.x + fill_w, track.center().y), 5.5, Color32::WHITE);
        }
    }

    changed
}

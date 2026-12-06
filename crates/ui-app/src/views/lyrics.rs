use std::time::{Duration, Instant};

use egui::{
    Align, Color32, CornerRadius, CursorIcon, FontId, Frame, Layout, Margin, Pos2, Rect, RichText,
    ScrollArea, Sense, Stroke, Ui, Vec2, pos2, vec2,
};
use ytm_core::{LyricLine, Lyrics, LyricsSource, PlaybackStatus};

use crate::anim;
use crate::app::{UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme::{self, AlbumPalette};
use crate::views;

const MANUAL_SCROLL_PAUSE: Duration = Duration::from_secs(4);

/// Full-stage Live Karaoke view with album-art-matched ambient glow, clickable Now Playing focus card,
/// and synchronized karaoke lyrics sweep stage.
pub fn render_full(app: &mut YtMusicApp, ui: &mut Ui, actions: &mut Vec<UiAction>) {
    let palette = app.palette();
    let avail_w = ui.available_width();
    let split_layout = avail_w >= 680.0;

    // Additional atmospheric radial spotlight behind the full karaoke stage
    let full_rect = ui.available_rect_before_wrap();
    theme::paint_radial_glow(
        ui.painter(),
        full_rect,
        pos2(
            full_rect.min.x + full_rect.width() * 0.58,
            full_rect.min.y + full_rect.height() * 0.45,
        ),
        full_rect.width() * 0.44,
        full_rect.height() * 0.48,
        palette.primary_alpha(34),
        Color32::TRANSPARENT,
    );

    Frame::new()
        .inner_margin(Margin::symmetric(24, 20))
        .show(ui, |ui| {
            // Header bar: Back/Forward + title + source badge + offset controls
            let compact_header = ui.available_width() < 640.0;
            ui.horizontal(|ui| {
                views::render_nav_history_buttons(app, ui, actions);
                ui.add_space(10.0);

                ui.label(
                    RichText::new("Karaoke Lyrics")
                        .size(23.0)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );
                if !compact_header {
                    ui.add_space(10.0);
                    render_source_badge(ui, &palette, &app.lyrics_state.lyrics);

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        render_offset_controls_rtl_safe(
                            ui,
                            &palette,
                            app.lyrics_state.offset_ms,
                            actions,
                        );
                    });
                }
            });

            if compact_header {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    render_source_badge(ui, &palette, &app.lyrics_state.lyrics);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        render_offset_controls_rtl_safe(
                            ui,
                            &palette,
                            app.lyrics_state.offset_ms,
                            actions,
                        );
                    });
                });
            }

            ui.add_space(16.0);

            if split_layout {
                let left_w = 224.0;
                let right_w = (ui.available_width() - left_w - 20.0).max(300.0);
                let stage_h = ui.available_height();

                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(left_w, stage_h),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            render_now_playing_focus_card(app, ui, &palette, actions);
                        },
                    );
                    ui.add_space(20.0);
                    ui.allocate_ui_with_layout(
                        vec2(right_w, stage_h),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            render_lyrics_stage(app, ui, &palette, false, actions);
                        },
                    );
                });
            } else {
                render_lyrics_stage(app, ui, &palette, false, actions);
            }
        });
}

/// Toggleable right-hand Karaoke side panel (~356px) that overlays alongside any library page.
pub fn render_side_panel(app: &mut YtMusicApp, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
    let palette = app.palette();
    let panel_w = (ctx.content_rect().width() * 0.36).clamp(260.0, 356.0);

    egui::SidePanel::right("karaoke_side_panel")
        .exact_width(panel_w)
        .resizable(false)
        .frame(
            Frame::new()
                .fill(palette.bg_sidebar)
                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                .inner_margin(Margin::symmetric(16, 16)),
        )
        .show(ctx, |ui| {
            // Subtle top ambient accent glow inside side panel
            let rect = ui.max_rect();
            theme::paint_vertical_gradient(
                ui.painter(),
                Rect::from_min_size(rect.min, vec2(rect.width(), 120.0)),
                palette.primary_alpha(26),
                Color32::TRANSPARENT,
            );

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Karaoke")
                        .size(16.5)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::icon_button(
                        ui,
                        Icon::Close,
                        28.0,
                        13.0,
                        theme::TEXT_SECONDARY,
                        theme::TEXT_PRIMARY,
                        None,
                        "Close Karaoke panel",
                    )
                    .clicked()
                    {
                        actions.push(UiAction::ToggleKaraokePanel);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::Expand,
                        28.0,
                        14.0,
                        theme::TEXT_SECONDARY,
                        palette.primary_hover,
                        None,
                        "Open Full-Stage Karaoke",
                    )
                    .clicked()
                    {
                        actions.push(UiAction::OpenFullKaraoke);
                    }
                });
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                render_source_badge(ui, &palette, &app.lyrics_state.lyrics);
            });
            ui.add_space(8.0);
            render_offset_controls(ui, &palette, app.lyrics_state.offset_ms, actions);
            ui.add_space(12.0);
            ui.separator();
            ui.add_space(8.0);

            render_lyrics_stage(app, ui, &palette, true, actions);
        });
}

fn render_now_playing_focus_card(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    actions: &mut Vec<UiAction>,
) {
    let Some(track) = app.snapshot.current_track.clone() else {
        Frame::new()
            .fill(palette.bg_surface)
            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(20))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("Nothing Playing")
                        .size(15.0)
                        .strong()
                        .color(theme::TEXT_SECONDARY),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Pick any track to launch synchronized karaoke lyrics.")
                        .size(12.5)
                        .color(theme::TEXT_MUTED),
                );
            });
        return;
    };

    Frame::new()
        .fill(palette.bg_surface)
        .stroke(Stroke::new(
            1.0_f32,
            theme::blend_rgb(palette.border_subtle, palette.primary, 0.30),
        ))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let art_side = (ui.available_width()).min(194.0);
            let (art_rect, _) = ui.allocate_exact_size(Vec2::splat(art_side), Sense::hover());

            // Subtle album-matched ambient aura (gently breathes while playing & focused)
            let is_playing = matches!(app.snapshot.status, PlaybackStatus::Playing);
            let breath =
                anim::playing_breath(ui.ctx(), ui.id().with("karaoke_art_breath"), is_playing);
            theme::paint_radial_glow(
                ui.painter(),
                art_rect.expand(24.0),
                art_rect.center(),
                art_side * (0.64 + breath * 0.05),
                art_side * (0.64 + breath * 0.05),
                palette.primary_alpha((44.0 + breath * 26.0).round() as u8),
                Color32::TRANSPARENT,
            );
            ui.painter().rect_filled(
                art_rect.expand(2.5),
                CornerRadius::same(13),
                palette.primary_alpha((28.0 + breath * 26.0).round() as u8),
            );
            app.art_cache.paint_thumbnail(
                ui,
                art_rect,
                track.thumbnail_url.as_deref(),
                CornerRadius::same(10),
                &track.video_id,
            );
            ui.painter().rect_stroke(
                art_rect,
                CornerRadius::same(10),
                Stroke::new(
                    1.0_f32,
                    palette.primary_alpha((42.0 + breath * 68.0).round() as u8),
                ),
                egui::StrokeKind::Inside,
            );

            ui.add_space(12.0);
            ui.label(
                RichText::new(&track.title)
                    .size(16.0)
                    .strong()
                    .color(theme::TEXT_PRIMARY),
            );
            ui.add_space(3.0);

            // Clickable artists right on the Karaoke focus card!
            let links = track.artist_links();
            views::clickable_artists_line(
                ui,
                palette,
                &links,
                13.0,
                theme::TEXT_SECONDARY,
                actions,
            );

            if let Some(album) = &track.album {
                if !album.is_empty() {
                    ui.add_space(3.0);
                    ui.label(RichText::new(album).size(11.8).color(theme::TEXT_MUTED));
                }
            }
            ui.add_space(10.0);
            ui.label(
                RichText::new("Click any lyric line to seek instantly.")
                    .size(11.2)
                    .color(theme::TEXT_MUTED),
            );
        });
}

fn render_source_badge(ui: &mut Ui, palette: &AlbumPalette, lyrics: &Lyrics) {
    match lyrics {
        Lyrics::Synced {
            source: LyricsSource::YouTubeMusic,
            ..
        } => theme::badge(ui, palette, "YouTube Music Synced", true),
        Lyrics::Synced {
            source: LyricsSource::LrcLib,
            ..
        } => theme::badge(ui, palette, "LRCLIB Synced", true),
        Lyrics::Synced { .. } => theme::badge(ui, palette, "Synced Lyrics", true),
        Lyrics::Plain { .. } => theme::badge(ui, palette, "Plain Lyrics", false),
        Lyrics::Instrumental => theme::badge(ui, palette, "Instrumental", false),
        Lyrics::Unavailable => {}
    }
}

fn render_offset_controls_rtl_safe(
    ui: &mut Ui,
    palette: &AlbumPalette,
    offset_ms: i64,
    actions: &mut Vec<UiAction>,
) {
    ui.spacing_mut().item_spacing.x = 6.0;
    if theme::pill_button(ui, palette, "+0.25s", false)
        .on_hover_text("Shift lyrics later by 0.25s")
        .clicked()
    {
        actions.push(UiAction::AdjustLyricsOffset(250));
    }

    let offset_secs = offset_ms as f32 / 1000.0;
    let label = if offset_ms == 0 {
        "0.0s".to_owned()
    } else {
        format!("{offset_secs:+.2}s")
    };
    if theme::pill_button(ui, palette, &label, offset_ms != 0)
        .on_hover_text("Click to reset timing offset to 0.0s")
        .clicked()
    {
        actions.push(UiAction::ResetLyricsOffset);
    }

    if theme::pill_button(ui, palette, "-0.25s", false)
        .on_hover_text("Shift lyrics earlier by 0.25s")
        .clicked()
    {
        actions.push(UiAction::AdjustLyricsOffset(-250));
    }

    ui.label(RichText::new("Sync").size(11.5).color(theme::TEXT_MUTED));
}

fn render_offset_controls(
    ui: &mut Ui,
    palette: &AlbumPalette,
    offset_ms: i64,
    actions: &mut Vec<UiAction>,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new("Sync").size(11.5).color(theme::TEXT_MUTED));
        if theme::pill_button(ui, palette, "-0.25s", false)
            .on_hover_text("Shift lyrics earlier by 0.25s")
            .clicked()
        {
            actions.push(UiAction::AdjustLyricsOffset(-250));
        }

        let offset_secs = offset_ms as f32 / 1000.0;
        let label = if offset_ms == 0 {
            "0.0s".to_owned()
        } else {
            format!("{offset_secs:+.2}s")
        };
        if theme::pill_button(ui, palette, &label, offset_ms != 0)
            .on_hover_text("Click to reset timing offset to 0.0s")
            .clicked()
        {
            actions.push(UiAction::ResetLyricsOffset);
        }

        if theme::pill_button(ui, palette, "+0.25s", false)
            .on_hover_text("Shift lyrics later by 0.25s")
            .clicked()
        {
            actions.push(UiAction::AdjustLyricsOffset(250));
        }
    });
}

fn render_lyrics_stage(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    compact: bool,
    actions: &mut Vec<UiAction>,
) {
    if app.snapshot.current_track.is_none() {
        render_centered_message(
            ui,
            palette,
            Icon::Microphone,
            "Live Karaoke Ready",
            "Start playing a track to view synchronized lyrics with live word-progress sweep.",
        );
        return;
    }

    if app.lyrics_state.loading {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.spinner();
            ui.add_space(10.0);
            ui.label(
                RichText::new("Fetching synchronized lyrics…")
                    .size(14.0)
                    .color(theme::TEXT_SECONDARY),
            );
        });
        return;
    }

    let lyrics = app.lyrics_state.lyrics.clone();
    match lyrics {
        Lyrics::Synced { lines, .. } => {
            render_synced_karaoke(app, ui, palette, &lines, compact, actions);
        }
        Lyrics::Plain { text, .. } => {
            ScrollArea::vertical()
                .id_salt(("plain_lyrics", compact))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(8.0);
                    let font_size = if compact { 15.0 } else { 19.0 };
                    for line in text.lines() {
                        if line.trim().is_empty() {
                            ui.add_space(12.0);
                        } else {
                            ui.label(
                                RichText::new(line)
                                    .size(font_size)
                                    .color(theme::TEXT_SECONDARY),
                            );
                            ui.add_space(6.0);
                        }
                    }
                    ui.add_space(40.0);
                });
        }
        Lyrics::Instrumental => {
            render_centered_message(
                ui,
                palette,
                Icon::MusicNote,
                "Instrumental Track",
                "Enjoy the music — this track has no vocal lyrics.",
            );
        }
        Lyrics::Unavailable => {
            render_centered_message(
                ui,
                palette,
                Icon::Microphone,
                "Lyrics Unavailable",
                "We couldn't find timed or plain lyrics for this track.",
            );
        }
    }
}

fn render_synced_karaoke(
    app: &mut YtMusicApp,
    ui: &mut Ui,
    palette: &AlbumPalette,
    lines: &[LyricLine],
    compact: bool,
    actions: &mut Vec<UiAction>,
) {
    if lines.is_empty() {
        render_centered_message(
            ui,
            palette,
            Icon::Microphone,
            "Lyrics Unavailable",
            "No timed lyric lines were returned for this track.",
        );
        return;
    }

    let pos_ms = app.effective_position_ms();
    let effective_ms = (pos_ms as i64 + app.lyrics_state.offset_ms).max(0) as u64;
    let active_idx = app.lyrics_state.lyrics.active_line_index(effective_ms);

    let stage_rect = ui.available_rect_before_wrap();

    let pointer_in_stage = ui.rect_contains_pointer(stage_rect);
    let wheel_delta = ui.input(|i| i.raw_scroll_delta.y.abs());
    let drag_scrolling = pointer_in_stage && ui.input(|i| i.pointer.is_decidedly_dragging());
    if (pointer_in_stage && wheel_delta > 0.5) || drag_scrolling {
        app.lyrics_state.manual_scroll_until = Some(Instant::now() + MANUAL_SCROLL_PAUSE);
    }

    let manual_paused = app
        .lyrics_state
        .manual_scroll_until
        .is_some_and(|until| Instant::now() < until);
    if !manual_paused {
        app.lyrics_state.manual_scroll_until = None;
    }

    let line_changed = active_idx != app.lyrics_state.last_active_idx;
    let instant_jump = app.lyrics_state.force_resync;
    let should_auto_scroll = !manual_paused && (line_changed || instant_jump);
    let mut active_centered = false;

    let active_font = FontId::proportional(if compact { 20.0 } else { 27.0 });
    let inactive_font = FontId::proportional(if compact { 15.5 } else { 20.0 });
    let pad_x = if compact { 8.0 } else { 14.0 };

    ScrollArea::vertical()
        .id_salt(("synced_karaoke_scroll", compact))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let viewport_rect = ui.clip_rect();
            ui.add_space(if compact { 24.0 } else { 48.0 });

            for (idx, line) in lines.iter().enumerate() {
                let is_active = active_idx == Some(idx);
                let is_past = active_idx.is_some_and(|a| idx < a);
                let is_interlude = is_interlude_line(&line.text);

                let line_progress = if is_active {
                    compute_line_progress(effective_ms, line.start_ms, line.end_ms)
                } else if is_past {
                    1.0
                } else {
                    0.0
                };

                let response = if is_interlude {
                    render_interlude_dots(ui, palette, is_active, is_past, line_progress, compact)
                } else {
                    render_lyric_line(
                        ui,
                        palette,
                        idx,
                        compact,
                        &line.text,
                        is_active,
                        is_past,
                        line_progress,
                        if is_active {
                            active_font.clone()
                        } else {
                            inactive_font.clone()
                        },
                        pad_x,
                    )
                };

                if is_active {
                    let dist_from_center =
                        (response.rect.center().y - viewport_rect.center().y).abs();
                    active_centered = dist_from_center < 40.0;
                    if should_auto_scroll {
                        let target = response.rect.expand2(vec2(0.0, 20.0));
                        if instant_jump {
                            ui.scroll_to_rect_animation(
                                target,
                                Some(Align::Center),
                                egui::style::ScrollAnimation::none(),
                            );
                        } else {
                            ui.scroll_to_rect(target, Some(Align::Center));
                        }
                    }
                }

                if response.clicked() {
                    app.lyrics_state.manual_scroll_until = None;
                    app.lyrics_state.force_resync = true;
                    let seek_ms = compute_seek_target_ms(line.start_ms, app.lyrics_state.offset_ms);
                    actions.push(UiAction::SeekMs(seek_ms));
                }

                ui.add_space(if compact { 10.0 } else { 12.0 });
            }

            ui.add_space(if compact { 60.0 } else { 120.0 });
        });

    app.lyrics_state.last_active_idx = active_idx;
    if should_auto_scroll && (!instant_jump || active_centered) {
        app.lyrics_state.force_resync = false;
    }

    if manual_paused {
        let pill_rect = Rect::from_center_size(
            pos2(stage_rect.center().x, stage_rect.max.y - 28.0),
            vec2(118.0, 34.0),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(pill_rect), |ui| {
            ui.centered_and_justified(|ui| {
                if theme::accent_pill_button(ui, palette, "Re-sync").clicked() {
                    app.lyrics_state.manual_scroll_until = None;
                    app.lyrics_state.force_resync = true;
                }
            });
        });
    }
}

/// Computes normalized intra-line karaoke sweep progress in `[0.0, 1.0]`.
pub fn compute_line_progress(effective_ms: u64, start_ms: u64, end_ms: u64) -> f32 {
    let span = end_ms.saturating_sub(start_ms).max(1);
    let elapsed = effective_ms.saturating_sub(start_ms);
    (elapsed as f32 / span as f32).clamp(0.0, 1.0)
}

/// Computes playback seek target in milliseconds when clicking a lyric line with `offset_ms` active.
pub fn compute_seek_target_ms(line_start_ms: u64, offset_ms: i64) -> u64 {
    (line_start_ms as i64 - offset_ms).max(0) as u64
}

fn is_interlude_line(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.is_empty() || trimmed == "♪" || trimmed == "♫" || trimmed == "•••" || trimmed == "..."
}

fn render_interlude_dots(
    ui: &mut Ui,
    palette: &AlbumPalette,
    is_active: bool,
    is_past: bool,
    progress: f32,
    compact: bool,
) -> egui::Response {
    let h = if compact { 30.0 } else { 38.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let pad_x = if compact { 12.0 } else { 20.0 };
        let base_x = rect.min.x + pad_x;
        let cy = rect.center().y;
        let radius = if is_active { 5.0 } else { 3.5 };
        let spacing = 18.0;

        for i in 0..3 {
            let dot_t = ((progress * 3.0) - i as f32).clamp(0.0, 1.0);
            let color = if is_active {
                if dot_t > 0.5 {
                    palette.primary_hover
                } else if dot_t > 0.05 {
                    Color32::WHITE
                } else {
                    Color32::from_rgb(0x6D, 0x74, 0x86)
                }
            } else if is_past {
                Color32::from_rgb(0x49, 0x50, 0x61)
            } else {
                Color32::from_rgb(0x5E, 0x65, 0x78)
            };
            let r = if is_active {
                radius + dot_t * 1.6
            } else {
                radius
            };
            ui.painter()
                .circle_filled(pos2(base_x + i as f32 * spacing, cy), r, color);
        }
    }

    response
}

#[allow(clippy::too_many_arguments)]
fn render_lyric_line(
    ui: &mut Ui,
    palette: &AlbumPalette,
    line_idx: usize,
    compact: bool,
    text: &str,
    is_active: bool,
    is_past: bool,
    progress: f32,
    font_id: FontId,
    pad_x: f32,
) -> egui::Response {
    let line_id = ui.make_persistent_id(("karaoke_line", compact, line_idx));
    let active_t = anim::active_t_with_duration(ui.ctx(), line_id.with("act"), is_active, 0.20);

    let avail_w = ui.available_width();
    let indent_x = active_t * 3.5;
    let wrap_w = (avail_w - pad_x * 2.0 - indent_x).max(120.0);

    let inactive_color = if is_past {
        Color32::from_rgb(0x54, 0x5B, 0x6E)
    } else {
        Color32::from_rgb(0xA2, 0xAA, 0xBD)
    };
    let active_base = Color32::from_rgb(0x74, 0x7B, 0x8E);
    let base_color = theme::lerp_rgba(inactive_color, active_base, active_t);

    let galley = ui
        .painter()
        .layout(text.to_owned(), font_id, base_color, wrap_w);
    let pad_y = 6.0 + 4.0 * active_t;
    let desired = vec2(avail_w, galley.size().y + pad_y * 2.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let hover_t = anim::hover_t(ui.ctx(), line_id.with("hov"), hovered);

        if hover_t > 0.01 && active_t < 0.99 {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(8),
                Color32::from_rgba_unmultiplied(
                    0xFF,
                    0xFF,
                    0xFF,
                    (hover_t * (1.0 - active_t) * 12.0).round() as u8,
                ),
            );
        }
        if active_t > 0.01 {
            // Dynamic album-matched highlight backdrop + smoothly growing vertical accent bar
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(10),
                palette.primary_alpha((24.0 * active_t).round() as u8),
            );
            let bar_h = (rect.height() - 16.0).max(4.0) * active_t;
            let accent_bar = Rect::from_center_size(
                pos2(rect.min.x + 3.5, rect.center().y),
                vec2(3.0, bar_h.max(2.0)),
            );
            ui.painter().rect_filled(
                accent_bar,
                CornerRadius::same(2),
                theme::with_alpha(palette.primary, (active_t * 255.0).round() as u8),
            );
        }

        let text_pos = pos2(rect.min.x + pad_x + indent_x, rect.min.y + pad_y);

        if is_active {
            ui.painter().galley(text_pos, galley.clone(), base_color);

            let total_w: f32 = galley.rows.iter().map(|r| r.rect().width()).sum();
            let mut remaining = total_w * progress;

            for row in &galley.rows {
                let row_rect = row.rect().translate(text_pos.to_vec2());
                let row_w = row_rect.width().max(1.0);
                let fill_w = remaining.clamp(0.0, row_w);
                remaining = (remaining - row_w).max(0.0);

                if fill_w <= 0.5 {
                    continue;
                }

                let clip = Rect::from_min_max(
                    pos2(row_rect.min.x - 2.0, row_rect.min.y - 3.0),
                    pos2(row_rect.min.x + fill_w, row_rect.max.y + 4.0),
                )
                .intersect(ui.clip_rect());

                let clipped_painter = ui.painter().with_clip_rect(clip);
                // Dynamic album-art-matched luminous karaoke sweep glow shadow!
                clipped_painter.galley_with_override_text_color(
                    Pos2::new(text_pos.x, text_pos.y + 1.3),
                    galley.clone(),
                    palette.primary_alpha((150.0 * active_t).round() as u8),
                );
                // Crisp pure white swept foreground
                clipped_painter.galley_with_override_text_color(
                    text_pos,
                    galley.clone(),
                    theme::lerp_rgba(base_color, Color32::WHITE, active_t.max(0.35)),
                );
            }
        } else if hover_t > 0.01 {
            let fg = theme::lerp_rgba(base_color, theme::TEXT_PRIMARY, hover_t);
            ui.painter().galley_with_override_text_color(text_pos, galley, fg);
        } else {
            ui.painter().galley(text_pos, galley, base_color);
        }
    }

    response
}

fn render_centered_message(
    ui: &mut Ui,
    palette: &AlbumPalette,
    icon: Icon,
    title: &str,
    subtitle: &str,
) {
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(46.0), Sense::hover());
        ui.painter()
            .circle_filled(r.center(), 23.0, palette.bg_surface);
        icons::paint_icon(
            ui.painter(),
            Rect::from_center_size(r.center(), Vec2::splat(22.0)),
            icon,
            theme::TEXT_MUTED,
        );
        ui.add_space(12.0);
        ui.label(
            RichText::new(title)
                .size(17.0)
                .strong()
                .color(theme::TEXT_PRIMARY),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(subtitle)
                .size(13.0)
                .color(theme::TEXT_SECONDARY),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn karaoke_progress_clamps_smoothly() {
        assert_eq!(compute_line_progress(1000, 2000, 4000), 0.0);
        assert!((compute_line_progress(3000, 2000, 4000) - 0.5).abs() < 1e-5);
        assert_eq!(compute_line_progress(5000, 2000, 4000), 1.0);
        assert_eq!(compute_line_progress(2000, 2000, 2000), 0.0);
    }

    #[test]
    fn karaoke_seek_applies_timing_offset() {
        assert_eq!(compute_seek_target_ms(10_000, 0), 10_000);
        assert_eq!(compute_seek_target_ms(10_000, 500), 9_500);
        assert_eq!(compute_seek_target_ms(10_000, -500), 10_500);
        assert_eq!(compute_seek_target_ms(200, 500), 0);
    }
}

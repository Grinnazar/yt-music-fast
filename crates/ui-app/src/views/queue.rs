use egui::{
    Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, Stroke, Vec2, pos2, vec2,
};

use crate::app::{UiAction, YtMusicApp};
use crate::icons::{self, Icon};
use crate::theme;

/// Toggleable right-hand Up Next Queue drawer.
pub fn render(app: &mut YtMusicApp, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
    egui::SidePanel::right("up_next_queue_drawer")
        .exact_width(332.0)
        .resizable(false)
        .frame(
            Frame::new()
                .fill(theme::BG_CHROME)
                .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                .inner_margin(Margin::symmetric(16, 16)),
        )
        .show(ctx, |ui| {
            // Drawer header
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Up Next")
                        .size(16.5)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );
                ui.add_space(6.0);
                theme::badge(ui, &format!("{}", app.snapshot.queue.len()), false);

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::icon_button(
                        ui,
                        Icon::Close,
                        28.0,
                        13.0,
                        theme::TEXT_SECONDARY,
                        theme::TEXT_PRIMARY,
                        None,
                        "Close Queue (Q)",
                    )
                    .clicked()
                    {
                        actions.push(UiAction::ToggleQueueDrawer);
                    }
                    if !app.snapshot.queue.is_empty()
                        && theme::pill_button(ui, "Clear", false).clicked()
                    {
                        actions.push(UiAction::ClearQueue);
                    }
                });
            });

            ui.add_space(12.0);
            ui.separator();
            ui.add_space(8.0);

            if app.snapshot.queue.is_empty() {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                    icons::paint_icon(ui.painter(), r, Icon::Queue, theme::TEXT_MUTED);
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Your queue is empty")
                            .size(14.5)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Play a song or add tracks to build your Up Next list.")
                            .size(12.5)
                            .color(theme::TEXT_MUTED),
                    );
                });
                return;
            }

            let queue = app.snapshot.queue.clone();
            let current_idx = app.snapshot.queue_index;

            ScrollArea::vertical()
                .id_salt("queue_drawer_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (idx, track) in queue.iter().enumerate() {
                        let is_active = current_idx == Some(idx);
                        let row_h = 52.0;
                        let (rect, resp) = ui.allocate_exact_size(
                            vec2(ui.available_width(), row_h),
                            Sense::click(),
                        );
                        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

                        if ui.is_rect_visible(rect) {
                            let hovered = resp.hovered();
                            let bg = if is_active {
                                Color32::from_rgba_unmultiplied(0xFF, 0x3B, 0x5C, 24)
                            } else if hovered {
                                theme::BG_SURFACE
                            } else {
                                Color32::TRANSPARENT
                            };
                            if bg != Color32::TRANSPARENT {
                                ui.painter()
                                    .rect_filled(rect, CornerRadius::same(8), bg);
                            }
                            if is_active {
                                let bar = Rect::from_min_size(
                                    pos2(rect.min.x, rect.min.y + 10.0),
                                    vec2(3.0, row_h - 20.0),
                                );
                                ui.painter()
                                    .rect_filled(bar, CornerRadius::same(2), theme::ACCENT);
                            }

                            let art_rect = Rect::from_min_size(
                                pos2(rect.min.x + 8.0, rect.min.y + 7.0),
                                Vec2::splat(38.0),
                            );
                            app.art_cache.paint_thumbnail(
                                ui,
                                art_rect,
                                track.thumbnail_url.as_deref(),
                                CornerRadius::same(6),
                                &track.video_id,
                            );

                            let dur_w = 42.0;
                            let text_rect = Rect::from_min_max(
                                pos2(art_rect.max.x + 10.0, rect.min.y + 7.0),
                                pos2(rect.max.x - dur_w - 8.0, rect.max.y - 7.0),
                            );
                            let mut text_ui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(text_rect)
                                    .layout(Layout::top_down(Align::LEFT)),
                            );
                            text_ui.set_clip_rect(text_rect.intersect(ui.clip_rect()));
                            text_ui.spacing_mut().item_spacing.y = 2.0;
                            text_ui.add(
                                egui::Label::new(
                                    RichText::new(&track.title)
                                        .size(13.0)
                                        .strong()
                                        .color(if is_active {
                                            theme::ACCENT_HOVER
                                        } else {
                                            theme::TEXT_PRIMARY
                                        }),
                                )
                                .truncate(),
                            );
                            text_ui.add(
                                egui::Label::new(
                                    RichText::new(track.artists_display())
                                        .size(11.5)
                                        .color(theme::TEXT_SECONDARY),
                                )
                                .truncate(),
                            );

                            ui.painter().text(
                                pos2(rect.max.x - 8.0, rect.center().y),
                                egui::Align2::RIGHT_CENTER,
                                track.duration_display(),
                                egui::FontId::monospace(11.5),
                                if is_active {
                                    theme::ACCENT_HOVER
                                } else {
                                    theme::TEXT_MUTED
                                },
                            );
                        }

                        if resp.clicked() {
                            actions.push(UiAction::PlayQueueIndex(idx));
                        }
                    }
                });
        });
}

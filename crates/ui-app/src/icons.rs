use std::f32::consts::TAU;

use egui::{
    Color32, CornerRadius, CursorIcon, Painter, Pos2, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::theme;

/// Crisp DPI-independent vector icons painted directly with `egui::Painter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Next,
    Prev,
    Shuffle,
    Repeat,
    RepeatOne,
    ThumbsUp,
    ThumbsUpFilled,
    ThumbsDown,
    ThumbsDownFilled,
    Microphone,
    Queue,
    VolumeHigh,
    VolumeLow,
    VolumeMute,
    Home,
    Heart,
    HeartFilled,
    Playlist,
    Search,
    User,
    MusicNote,
    Refresh,
    Back,
    Close,
    Plus,
    PlayNext,
    SignOut,
    SignIn,
    Expand,
}

/// Paint a crisp vector icon inside `rect` using `color`.
pub fn paint_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height());
    let stroke_w = (s * 0.105).clamp(1.3, 2.3);
    let stroke = Stroke::new(stroke_w, color);

    match icon {
        Icon::Play => {
            let pts = vec![
                pos2(c.x - s * 0.24, c.y - s * 0.34),
                pos2(c.x + s * 0.36, c.y),
                pos2(c.x - s * 0.24, c.y + s * 0.34),
            ];
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Pause => {
            let bar_w = s * 0.20;
            let bar_h = s * 0.64;
            let gap = s * 0.14;
            let cr = CornerRadius::same((bar_w * 0.35).round().max(1.0) as u8);
            let left = Rect::from_center_size(pos2(c.x - gap * 0.5 - bar_w * 0.5, c.y), vec2(bar_w, bar_h));
            let right = Rect::from_center_size(pos2(c.x + gap * 0.5 + bar_w * 0.5, c.y), vec2(bar_w, bar_h));
            painter.rect_filled(left, cr, color);
            painter.rect_filled(right, cr, color);
        }
        Icon::Next => {
            let pts = vec![
                pos2(c.x - s * 0.32, c.y - s * 0.30),
                pos2(c.x + s * 0.14, c.y),
                pos2(c.x - s * 0.32, c.y + s * 0.30),
            ];
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
            let bar = Rect::from_center_size(pos2(c.x + s * 0.26, c.y), vec2(s * 0.13, s * 0.58));
            painter.rect_filled(bar, CornerRadius::same(1), color);
        }
        Icon::Prev => {
            let bar = Rect::from_center_size(pos2(c.x - s * 0.26, c.y), vec2(s * 0.13, s * 0.58));
            painter.rect_filled(bar, CornerRadius::same(1), color);
            let pts = vec![
                pos2(c.x + s * 0.32, c.y - s * 0.30),
                pos2(c.x - s * 0.14, c.y),
                pos2(c.x + s * 0.32, c.y + s * 0.30),
            ];
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Shuffle => {
            let x0 = c.x - s * 0.36;
            let x1 = c.x - s * 0.08;
            let x2 = c.x + s * 0.10;
            let x3 = c.x + s * 0.34;
            let yt = c.y - s * 0.22;
            let yb = c.y + s * 0.22;
            painter.add(Shape::line(vec![pos2(x0, yt), pos2(x1, yt), pos2(x2, yb), pos2(x3, yb)], stroke));
            painter.add(Shape::line(vec![pos2(x0, yb), pos2(x1, yb), pos2(x2, yt), pos2(x3, yt)], stroke));
            // Arrowheads on right ends
            let ah = s * 0.12;
            painter.line_segment([pos2(x3 - ah, yt - ah * 0.8), pos2(x3, yt)], stroke);
            painter.line_segment([pos2(x3 - ah, yt + ah * 0.8), pos2(x3, yt)], stroke);
            painter.line_segment([pos2(x3 - ah, yb - ah * 0.8), pos2(x3, yb)], stroke);
            painter.line_segment([pos2(x3 - ah, yb + ah * 0.8), pos2(x3, yb)], stroke);
        }
        Icon::Repeat | Icon::RepeatOne => {
            let x0 = c.x - s * 0.34;
            let x1 = c.x + s * 0.34;
            let yt = c.y - s * 0.22;
            let yb = c.y + s * 0.22;
            // Top loop segment -> right
            painter.add(Shape::line(
                vec![pos2(x0, c.y - s * 0.04), pos2(x0, yt), pos2(x1, yt)],
                stroke,
            ));
            // Bottom loop segment -> left
            painter.add(Shape::line(
                vec![pos2(x1, c.y + s * 0.04), pos2(x1, yb), pos2(x0, yb)],
                stroke,
            ));
            let ah = s * 0.12;
            // Top-right arrow
            painter.line_segment([pos2(x1 - ah, yt - ah * 0.8), pos2(x1, yt)], stroke);
            painter.line_segment([pos2(x1 - ah, yt + ah * 0.8), pos2(x1, yt)], stroke);
            // Bottom-left arrow
            painter.line_segment([pos2(x0 + ah, yb - ah * 0.8), pos2(x0, yb)], stroke);
            painter.line_segment([pos2(x0 + ah, yb + ah * 0.8), pos2(x0, yb)], stroke);

            if matches!(icon, Icon::RepeatOne) {
                painter.circle_filled(pos2(c.x, c.y), s * 0.13, color);
            }
        }
        Icon::ThumbsUp | Icon::ThumbsUpFilled => {
            let filled = matches!(icon, Icon::ThumbsUpFilled);
            paint_thumb(painter, c, s, false, filled, color, stroke);
        }
        Icon::ThumbsDown | Icon::ThumbsDownFilled => {
            let filled = matches!(icon, Icon::ThumbsDownFilled);
            paint_thumb(painter, c, s, true, filled, color, stroke);
        }
        Icon::Microphone => {
            // Capsule head
            let cap = Rect::from_center_size(
                pos2(c.x, c.y - s * 0.12),
                vec2(s * 0.28, s * 0.44),
            );
            let cr = CornerRadius::same((s * 0.14).round().max(2.0) as u8);
            painter.rect_stroke(cap, cr, stroke, StrokeKind::Middle);
            // Cradle arc
            let mut arc = Vec::with_capacity(13);
            let r = s * 0.25;
            for i in 0..=12 {
                let a = (i as f32 / 12.0) * std::f32::consts::PI;
                arc.push(pos2(c.x + a.cos() * r, c.y - s * 0.02 + a.sin() * r));
            }
            painter.add(Shape::line(arc, stroke));
            // Stem + base
            painter.line_segment([pos2(c.x, c.y + s * 0.23), pos2(c.x, c.y + s * 0.38)], stroke);
            painter.line_segment(
                [pos2(c.x - s * 0.18, c.y + s * 0.38), pos2(c.x + s * 0.18, c.y + s * 0.38)],
                stroke,
            );
        }
        Icon::Queue => {
            let x0 = c.x - s * 0.34;
            let x1 = c.x + s * 0.34;
            painter.line_segment([pos2(x0, c.y - s * 0.24), pos2(x1, c.y - s * 0.24)], stroke);
            painter.line_segment([pos2(x0, c.y), pos2(x1, c.y)], stroke);
            painter.line_segment([pos2(x0, c.y + s * 0.24), pos2(c.x + s * 0.04, c.y + s * 0.24)], stroke);
            // Small play triangle at bottom-right
            let tri = vec![
                pos2(c.x + s * 0.14, c.y + s * 0.12),
                pos2(c.x + s * 0.36, c.y + s * 0.24),
                pos2(c.x + s * 0.14, c.y + s * 0.36),
            ];
            painter.add(Shape::convex_polygon(tri, color, Stroke::NONE));
        }
        Icon::VolumeHigh | Icon::VolumeLow | Icon::VolumeMute => {
            // Speaker cone
            let pts = vec![
                pos2(c.x - s * 0.34, c.y - s * 0.12),
                pos2(c.x - s * 0.16, c.y - s * 0.12),
                pos2(c.x + s * 0.04, c.y - s * 0.30),
                pos2(c.x + s * 0.04, c.y + s * 0.30),
                pos2(c.x - s * 0.16, c.y + s * 0.12),
                pos2(c.x - s * 0.34, c.y + s * 0.12),
            ];
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));

            match icon {
                Icon::VolumeMute => {
                    let x0 = c.x + s * 0.14;
                    let x1 = c.x + s * 0.36;
                    let y0 = c.y - s * 0.12;
                    let y1 = c.y + s * 0.12;
                    painter.line_segment([pos2(x0, y0), pos2(x1, y1)], stroke);
                    painter.line_segment([pos2(x1, y0), pos2(x0, y1)], stroke);
                }
                Icon::VolumeLow => {
                    paint_sound_wave(painter, pos2(c.x + s * 0.06, c.y), s * 0.17, stroke);
                }
                Icon::VolumeHigh => {
                    paint_sound_wave(painter, pos2(c.x + s * 0.06, c.y), s * 0.16, stroke);
                    paint_sound_wave(painter, pos2(c.x + s * 0.06, c.y), s * 0.29, stroke);
                }
                _ => {}
            }
        }
        Icon::Home => {
            // Compass / Discover icon: crisp circle + tilted diamond needle
            painter.circle_stroke(c, s * 0.36, stroke);
            let needle = vec![
                pos2(c.x + s * 0.17, c.y - s * 0.17),
                pos2(c.x + s * 0.05, c.y + s * 0.05),
                pos2(c.x - s * 0.17, c.y + s * 0.17),
                pos2(c.x - s * 0.05, c.y - s * 0.05),
            ];
            painter.add(Shape::convex_polygon(needle, color, Stroke::NONE));
        }
        Icon::Heart | Icon::HeartFilled => {
            let filled = matches!(icon, Icon::HeartFilled);
            paint_heart(painter, c, s * 0.36, filled, color, stroke);
        }
        Icon::Playlist => {
            let x0 = c.x - s * 0.34;
            let x1 = c.x + s * 0.12;
            painter.line_segment([pos2(x0, c.y - s * 0.24), pos2(x1, c.y - s * 0.24)], stroke);
            painter.line_segment([pos2(x0, c.y - s * 0.02), pos2(x1, c.y - s * 0.02)], stroke);
            painter.line_segment([pos2(x0, c.y + s * 0.20), pos2(c.x - s * 0.02, c.y + s * 0.20)], stroke);
            // Note stem & head on right
            let nx = c.x + s * 0.26;
            painter.line_segment([pos2(nx, c.y - s * 0.22), pos2(nx, c.y + s * 0.20)], stroke);
            painter.line_segment([pos2(nx, c.y - s * 0.22), pos2(nx + s * 0.13, c.y - s * 0.15)], stroke);
            painter.circle_filled(pos2(nx - s * 0.07, c.y + s * 0.22), s * 0.10, color);
        }
        Icon::Search => {
            let lens = pos2(c.x - s * 0.06, c.y - s * 0.06);
            let r = s * 0.25;
            painter.circle_stroke(lens, r, stroke);
            let dir = vec2(0.707, 0.707);
            painter.line_segment([lens + dir * r, lens + dir * (r + s * 0.24)], stroke);
        }
        Icon::User => {
            painter.circle_stroke(pos2(c.x, c.y - s * 0.16), s * 0.15, stroke);
            let mut shoulders = Vec::with_capacity(11);
            for i in 0..=10 {
                let t = i as f32 / 10.0;
                let a = std::f32::consts::PI * (1.0 + t);
                shoulders.push(pos2(
                    c.x + a.cos() * s * 0.30,
                    c.y + s * 0.34 + a.sin() * s * 0.22,
                ));
            }
            painter.add(Shape::line(shoulders, stroke));
        }
        Icon::MusicNote => {
            let x1 = c.x - s * 0.10;
            let x2 = c.x + s * 0.24;
            let yt1 = c.y - s * 0.24;
            let yt2 = c.y - s * 0.32;
            let yb1 = c.y + s * 0.22;
            let yb2 = c.y + s * 0.14;
            // Beam
            painter.line_segment([pos2(x1, yt1), pos2(x2, yt2)], Stroke::new(stroke_w * 1.4, color));
            // Stems
            painter.line_segment([pos2(x1, yt1), pos2(x1, yb1)], stroke);
            painter.line_segment([pos2(x2, yt2), pos2(x2, yb2)], stroke);
            // Note heads
            painter.circle_filled(pos2(x1 - s * 0.07, yb1), s * 0.10, color);
            painter.circle_filled(pos2(x2 - s * 0.07, yb2), s * 0.10, color);
        }
        Icon::Refresh => {
            let r = s * 0.28;
            let mut pts = Vec::with_capacity(18);
            for i in 0..=16 {
                let a = -0.5 + (i as f32 / 16.0) * (TAU * 0.78);
                pts.push(pos2(c.x + a.cos() * r, c.y + a.sin() * r));
            }
            painter.add(Shape::line(pts, stroke));
            let tip = pos2(c.x + (-0.5f32).cos() * r, c.y + (-0.5f32).sin() * r);
            painter.line_segment([tip, tip + vec2(-s * 0.14, -s * 0.02)], stroke);
            painter.line_segment([tip, tip + vec2(-s * 0.01, -s * 0.15)], stroke);
        }
        Icon::Back => {
            let xl = c.x - s * 0.28;
            let xr = c.x + s * 0.28;
            painter.line_segment([pos2(xl, c.y), pos2(xr, c.y)], stroke);
            painter.line_segment([pos2(xl, c.y), pos2(xl + s * 0.22, c.y - s * 0.22)], stroke);
            painter.line_segment([pos2(xl, c.y), pos2(xl + s * 0.22, c.y + s * 0.22)], stroke);
        }
        Icon::Close => {
            let d = s * 0.24;
            painter.line_segment([pos2(c.x - d, c.y - d), pos2(c.x + d, c.y + d)], stroke);
            painter.line_segment([pos2(c.x + d, c.y - d), pos2(c.x - d, c.y + d)], stroke);
        }
        Icon::Plus => {
            let d = s * 0.28;
            painter.line_segment([pos2(c.x - d, c.y), pos2(c.x + d, c.y)], stroke);
            painter.line_segment([pos2(c.x, c.y - d), pos2(c.x, c.y + d)], stroke);
        }
        Icon::PlayNext => {
            let tri = vec![
                pos2(c.x - s * 0.34, c.y - s * 0.26),
                pos2(c.x - s * 0.04, c.y - s * 0.08),
                pos2(c.x - s * 0.34, c.y + s * 0.10),
            ];
            painter.add(Shape::convex_polygon(tri, color, Stroke::NONE));
            painter.line_segment(
                [pos2(c.x + s * 0.04, c.y - s * 0.14), pos2(c.x + s * 0.34, c.y - s * 0.14)],
                stroke,
            );
            painter.line_segment(
                [pos2(c.x + s * 0.04, c.y + s * 0.06), pos2(c.x + s * 0.34, c.y + s * 0.06)],
                stroke,
            );
            painter.line_segment(
                [pos2(c.x - s * 0.28, c.y + s * 0.26), pos2(c.x + s * 0.34, c.y + s * 0.26)],
                stroke,
            );
        }
        Icon::SignOut => {
            let door = Rect::from_min_max(
                pos2(c.x - s * 0.34, c.y - s * 0.30),
                pos2(c.x + s * 0.04, c.y + s * 0.30),
            );
            painter.add(Shape::line(
                vec![
                    door.right_top(),
                    door.left_top(),
                    door.left_bottom(),
                    door.right_bottom(),
                ],
                stroke,
            ));
            painter.line_segment([pos2(c.x - s * 0.08, c.y), pos2(c.x + s * 0.34, c.y)], stroke);
            painter.line_segment(
                [pos2(c.x + s * 0.18, c.y - s * 0.16), pos2(c.x + s * 0.34, c.y)],
                stroke,
            );
            painter.line_segment(
                [pos2(c.x + s * 0.18, c.y + s * 0.16), pos2(c.x + s * 0.34, c.y)],
                stroke,
            );
        }
        Icon::SignIn => {
            let door = Rect::from_min_max(
                pos2(c.x - s * 0.04, c.y - s * 0.30),
                pos2(c.x + s * 0.34, c.y + s * 0.30),
            );
            painter.add(Shape::line(
                vec![
                    door.left_top(),
                    door.right_top(),
                    door.right_bottom(),
                    door.left_bottom(),
                ],
                stroke,
            ));
            painter.line_segment([pos2(c.x - s * 0.34, c.y), pos2(c.x + s * 0.12, c.y)], stroke);
            painter.line_segment(
                [pos2(c.x - s * 0.04, c.y - s * 0.16), pos2(c.x + s * 0.12, c.y)],
                stroke,
            );
            painter.line_segment(
                [pos2(c.x - s * 0.04, c.y + s * 0.16), pos2(c.x + s * 0.12, c.y)],
                stroke,
            );
        }
        Icon::Expand => {
            let d = s * 0.30;
            let arm = s * 0.18;
            // Top-right corner
            painter.add(Shape::line(
                vec![pos2(c.x + d - arm, c.y - d), pos2(c.x + d, c.y - d), pos2(c.x + d, c.y - d + arm)],
                stroke,
            ));
            // Bottom-left corner
            painter.add(Shape::line(
                vec![pos2(c.x - d + arm, c.y + d), pos2(c.x - d, c.y + d), pos2(c.x - d, c.y + d - arm)],
                stroke,
            ));
        }
    }
}

fn paint_sound_wave(painter: &Painter, origin: Pos2, r: f32, stroke: Stroke) {
    let mut pts = Vec::with_capacity(9);
    for i in 0..=8 {
        let t = -0.68 + (i as f32 / 8.0) * 1.36;
        pts.push(pos2(origin.x + t.cos() * r, origin.y + t.sin() * r));
    }
    painter.add(Shape::line(pts, stroke));
}

fn paint_thumb(
    painter: &Painter,
    c: Pos2,
    s: f32,
    down: bool,
    filled: bool,
    color: Color32,
    stroke: Stroke,
) {
    let flip = if down { -1.0 } else { 1.0 };
    let p = |dx: f32, dy: f32| pos2(c.x + dx * s, c.y + dy * s * flip);

    // Cuff on left
    let cuff = Rect::from_two_pos(p(-0.36, -0.06), p(-0.20, 0.32));
    if filled {
        painter.rect_filled(cuff, CornerRadius::same(1), color);
    } else {
        painter.rect_stroke(cuff, CornerRadius::same(1), stroke, StrokeKind::Middle);
    }

    // Palm + thumb silhouette
    let outline = vec![
        p(-0.16, -0.04),
        p(-0.02, -0.34),
        p(0.08, -0.32),
        p(0.06, -0.08),
        p(0.32, -0.08),
        p(0.35, 0.02),
        p(0.27, 0.32),
        p(-0.16, 0.32),
    ];

    if filled {
        // Decompose into two convex polygons (palm + thumb)
        let thumb_poly = vec![p(-0.16, -0.04), p(-0.02, -0.34), p(0.08, -0.32), p(0.06, -0.04)];
        let palm_poly = vec![
            p(-0.16, -0.06),
            p(0.32, -0.06),
            p(0.35, 0.03),
            p(0.27, 0.32),
            p(-0.16, 0.32),
        ];
        painter.add(Shape::convex_polygon(thumb_poly, color, Stroke::NONE));
        painter.add(Shape::convex_polygon(palm_poly, color, Stroke::NONE));
    } else {
        painter.add(Shape::closed_line(outline, stroke));
    }
}

fn paint_heart(
    painter: &Painter,
    c: Pos2,
    r: f32,
    filled: bool,
    color: Color32,
    stroke: Stroke,
) {
    if filled {
        // Two lobes + lower triangle
        let lobe_r = r * 0.56;
        let left_c = pos2(c.x - r * 0.44, c.y - r * 0.22);
        let right_c = pos2(c.x + r * 0.44, c.y - r * 0.22);
        painter.circle_filled(left_c, lobe_r, color);
        painter.circle_filled(right_c, lobe_r, color);
        let tri = vec![
            pos2(c.x - r * 0.94, c.y - r * 0.02),
            pos2(c.x + r * 0.94, c.y - r * 0.02),
            pos2(c.x, c.y + r * 0.96),
        ];
        painter.add(Shape::convex_polygon(tri, color, Stroke::NONE));
    } else {
        let mut pts = Vec::with_capacity(28);
        for i in 0..28 {
            let t = (i as f32 / 28.0) * TAU;
            let x = 16.0 * t.sin().powi(3);
            let y = -(13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos());
            pts.push(pos2(c.x + x * (r / 16.5), c.y + y * (r / 16.5)));
        }
        painter.add(Shape::closed_line(pts, stroke));
    }
}

/// Interactive square vector icon button with crisp hover pill and tooltip.
#[allow(clippy::too_many_arguments)]
pub fn icon_button(
    ui: &mut Ui,
    icon: Icon,
    button_size: f32,
    icon_size: f32,
    color: Color32,
    hover_color: Color32,
    active_bg: Option<Color32>,
    tooltip: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(button_size), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let bg = if let Some(bg) = active_bg {
            if hovered {
                theme::BORDER_SUBTLE
            } else {
                bg
            }
        } else if hovered {
            theme::BORDER_SUBTLE
        } else {
            Color32::TRANSPARENT
        };

        if bg != Color32::TRANSPARENT {
            ui.painter()
                .rect_filled(rect, CornerRadius::same((button_size * 0.5) as u8), bg);
        }

        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(icon_size));
        let fg = if hovered { hover_color } else { color };
        paint_icon(ui.painter(), icon_rect, icon, fg);
    }

    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
}

/// Circular primary Play/Pause transport button with optional buffering ring.
pub fn play_circle_button(ui: &mut Ui, playing: bool, buffering: bool, diameter: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let hovered = response.hovered();
        let fill = if hovered {
            theme::ACCENT_HOVER
        } else {
            theme::ACCENT
        };

        // Subtle outer glow
        painter.circle_filled(
            rect.center(),
            diameter * 0.5 + if hovered { 2.5 } else { 1.5 },
            Color32::from_rgba_unmultiplied(0xFF, 0x3B, 0x5C, if hovered { 55 } else { 30 }),
        );
        painter.circle_filled(rect.center(), diameter * 0.5, fill);

        if buffering {
            let t = ui.input(|i| i.time) as f32;
            let r = diameter * 0.5 + 3.0;
            let mut arc = Vec::with_capacity(14);
            for i in 0..=12 {
                let a = t * 5.0 + (i as f32 / 12.0) * 1.9;
                arc.push(pos2(rect.center().x + a.cos() * r, rect.center().y + a.sin() * r));
            }
            painter.add(Shape::line(arc, Stroke::new(2.0_f32, Color32::WHITE)));
        }

        let icon = if playing { Icon::Pause } else { Icon::Play };
        let offset_x = if playing { 0.0 } else { diameter * 0.04 };
        let icon_rect = Rect::from_center_size(
            pos2(rect.center().x + offset_x, rect.center().y),
            Vec2::splat(diameter * 0.48),
        );
        paint_icon(painter, icon_rect, icon, Color32::WHITE);
    }

    response.on_hover_text(if playing { "Pause (Space)" } else { "Play (Space)" })
}

/// Tasteful obsidian studio placeholder artwork for tracks/playlists without a loaded thumbnail.
pub fn paint_art_placeholder(
    painter: &Painter,
    rect: Rect,
    corner_radius: CornerRadius,
    seed: &str,
) {
    let hash = seed
        .bytes()
        .fold(2166136261u32, |acc, b| acc.wrapping_mul(16777619) ^ b as u32);
    let accent_tones = [
        Color32::from_rgb(0x2A, 0x1A, 0x24),
        Color32::from_rgb(0x1B, 0x22, 0x34),
        Color32::from_rgb(0x24, 0x1E, 0x32),
        Color32::from_rgb(0x19, 0x29, 0x2A),
        Color32::from_rgb(0x2D, 0x21, 0x1D),
    ];
    let bg = accent_tones[(hash as usize) % accent_tones.len()];

    painter.rect(
        rect,
        corner_radius,
        bg,
        Stroke::new(1.0_f32, theme::BORDER_SUBTLE),
        StrokeKind::Inside,
    );

    let icon_size = (rect.width().min(rect.height()) * 0.36).clamp(14.0, 44.0);
    let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(icon_size));
    paint_icon(painter, icon_rect, Icon::MusicNote, theme::TEXT_MUTED);
}

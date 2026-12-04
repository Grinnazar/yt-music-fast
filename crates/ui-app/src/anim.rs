use std::f32::consts::PI;
use std::hash::Hash;
use std::time::{Duration, Instant};

use egui::{Color32, CornerRadius, Id, Painter, Rect, Ui, pos2};

/// Bounded repaint cadence (~42 FPS) while actively playing, focused, visible, and animations enabled.
pub const PLAYING_REPAINT_INTERVAL: Duration = Duration::from_millis(24);
/// Smooth 60 FPS cadence strictly for short, finite one-shot UI transitions.
pub const TRANSITION_REPAINT_INTERVAL: Duration = Duration::from_millis(16);

/// Deterministic mid-motion timestamp (seconds) used in `--screenshot` mode so the playing
/// equalizer bars and breathing accent border always render at a clean, photogenic pose.
pub const SCREENSHOT_ANIM_TIME: f64 = 1.08;

/// Fast, crisp view content transition duration (130ms).
pub const VIEW_TRANSITION_DURATION: Duration = Duration::from_millis(130);
/// Album artwork load fade-in duration (180ms).
pub const ART_FADE_DURATION: Duration = Duration::from_millis(180);
/// One-shot tactile Like pulse duration (280ms).
pub const LIKE_PULSE_DURATION: Duration = Duration::from_millis(280);
/// Toast enter slide/fade duration (160ms).
pub const TOAST_ENTER_DURATION: Duration = Duration::from_millis(160);
/// Toast exit fade-out window before dismissal (220ms).
pub const TOAST_EXIT_DURATION: Duration = Duration::from_millis(220);

/// Default hover transition duration in seconds (120ms).
pub const HOVER_SECS: f32 = 0.12;
/// Default active / toggle transition duration in seconds (140ms).
pub const ACTIVE_SECS: f32 = 0.14;
/// Press-down scale transition duration in seconds (75ms).
pub const PRESS_SECS: f32 = 0.075;
/// Resting tactile press scale (0.94 on press, 1.0 at rest).
pub const PRESS_SCALE_DOWN: f32 = 0.94;
/// Equalizer smooth settle time when pausing or losing window focus (220ms).
pub const EQ_SETTLE_SECS: f32 = 0.22;
/// Gentle breathing accent period while playing (4.2 seconds).
pub const BREATH_PERIOD_SECS: f64 = 4.2;

const FRAME_STATE_KEY: &str = "resona_anim_frame_state";
const LIKE_PULSES_KEY: &str = "resona_anim_like_pulses";
const MAX_TRACKED_PULSES: usize = 8;

/// Per-frame animation configuration stored in `egui::Context` temporary data so shared
/// components (`icons`, `art_cache`, `theme`, views) automatically respect `animations_enabled`,
/// visibility, and deterministic `--screenshot` mode without bloating every widget signature.
#[derive(Debug, Clone, Copy)]
struct AnimFrameState {
    animations_enabled: bool,
    screenshot_mode: bool,
    window_visible: bool,
}

impl Default for AnimFrameState {
    fn default() -> Self {
        Self {
            animations_enabled: true,
            screenshot_mode: false,
            window_visible: true,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct LikePulseList {
    entries: Vec<(String, Instant)>,
}

// ============================================================================
// Easing Functions
// ============================================================================

/// Fast-start, gentle-settle cubic ease-out (`1 - (1 - t)^3`).
#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    1.0 - inv * inv * inv
}

/// Extra-crisp quartic ease-out (`1 - (1 - t)^4`) for snappy micro-interactions.
#[inline]
pub fn ease_out_quart(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let inv2 = inv * inv;
    1.0 - inv2 * inv2
}

/// Smooth sinusoidal ease-in-out for calm breathing accents.
#[inline]
pub fn ease_in_out_sine(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    0.5 - 0.5 * (t * PI).cos()
}

// ============================================================================
// Frame Sync & Strict Focus / Visibility Gating
// ============================================================================

/// Updates per-frame animation flags on `ctx`. Call once at the start of `eframe::App::update`.
pub fn sync_frame_state(
    ctx: &egui::Context,
    animations_enabled: bool,
    screenshot_mode: bool,
    window_visible: bool,
) {
    let state = AnimFrameState {
        animations_enabled,
        screenshot_mode,
        window_visible,
    };
    ctx.data_mut(|d| d.insert_temp(Id::new(FRAME_STATE_KEY), state));
}

fn frame_state(ctx: &egui::Context) -> AnimFrameState {
    ctx.data(|d| d.get_temp::<AnimFrameState>(Id::new(FRAME_STATE_KEY)))
        .unwrap_or_default()
}

/// Returns whether UI animations are enabled in user settings for this frame.
#[inline]
pub fn animations_enabled(ctx: &egui::Context) -> bool {
    frame_state(ctx).animations_enabled
}

/// Returns whether deterministic `--screenshot` capture mode is active.
#[inline]
pub fn is_screenshot_mode(ctx: &egui::Context) -> bool {
    frame_state(ctx).screenshot_mode
}

/// Reads OS window focus from `egui::ViewportInfo` (defaults to `true` when platform omits it).
#[inline]
pub fn is_window_focused(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().focused).unwrap_or(true)
}

/// Returns `true` when the window is neither minimized nor hidden (e.g. hidden to system tray).
#[inline]
pub fn is_window_visible(ctx: &egui::Context) -> bool {
    let not_minimized = !ctx.input(|i| i.viewport().minimized.unwrap_or(false));
    not_minimized && frame_state(ctx).window_visible
}

/// Pure gating predicate for continuous playback animations (100% unit-testable).
#[inline]
pub const fn should_animate_playing_state(
    is_playing: bool,
    is_focused: bool,
    window_visible: bool,
    animations_enabled: bool,
) -> bool {
    is_playing && is_focused && window_visible && animations_enabled
}

/// Returns `true` ONLY when continuous playback animations should actively run right now:
/// track is playing, window is focused and visible (not minimized/hidden), and animations are enabled.
#[inline]
pub fn should_animate_playing(
    ctx: &egui::Context,
    is_playing: bool,
    animations_enabled: bool,
) -> bool {
    should_animate_playing_state(
        is_playing,
        is_window_focused(ctx),
        is_window_visible(ctx),
        animations_enabled,
    )
}

/// Returns `true` when playback visuals (equalizer bars, subtle album border breath) should render
/// in their active state. In `--screenshot` mode, deterministically shows the mid-motion state
/// whenever `is_playing && animations_enabled` regardless of headless window focus.
#[inline]
pub fn should_animate_playing_visual(
    ctx: &egui::Context,
    is_playing: bool,
    animations_enabled: bool,
) -> bool {
    if is_screenshot_mode(ctx) {
        is_playing && animations_enabled
    } else {
        should_animate_playing(ctx, is_playing, animations_enabled)
    }
}

/// Returns `true` when `schedule_repaint` should schedule bounded continuous repaints (~42 FPS).
/// Always `false` when unfocused, minimized/hidden, paused, disabled, or in `--screenshot` mode.
#[inline]
pub fn should_schedule_playing_repaint(
    ctx: &egui::Context,
    is_playing: bool,
    animations_enabled: bool,
) -> bool {
    if is_screenshot_mode(ctx) {
        return false;
    }
    should_animate_playing(ctx, is_playing, animations_enabled)
}

/// Returns animation clock in seconds (deterministic `SCREENSHOT_ANIM_TIME` in `--screenshot` mode).
#[inline]
pub fn anim_time(ctx: &egui::Context) -> f64 {
    if is_screenshot_mode(ctx) {
        SCREENSHOT_ANIM_TIME
    } else {
        ctx.input(|i| i.time)
    }
}

// ============================================================================
// Reusable Gated Micro-Transition Primitives
// ============================================================================

/// Smooth `0.0 -> 1.0` hover transition (~120ms, eased). Snaps instantly when animations are disabled
/// or in `--screenshot` mode.
#[inline]
pub fn hover_t(ctx: &egui::Context, id: Id, hovered: bool) -> f32 {
    hover_t_with_duration(ctx, id, hovered, HOVER_SECS)
}

/// Smooth `0.0 -> 1.0` hover transition with custom duration in seconds.
#[inline]
pub fn hover_t_with_duration(ctx: &egui::Context, id: Id, hovered: bool, duration_secs: f32) -> f32 {
    if !animations_enabled(ctx) || is_screenshot_mode(ctx) || !is_window_visible(ctx) {
        return if hovered { 1.0 } else { 0.0 };
    }
    ease_out_cubic(ctx.animate_bool_with_time(id, hovered, duration_secs))
}

/// Smooth `0.0 -> 1.0` active-state transition (~140ms, eased).
#[inline]
pub fn active_t(ctx: &egui::Context, id: Id, active: bool) -> f32 {
    active_t_with_duration(ctx, id, active, ACTIVE_SECS)
}

/// Smooth `0.0 -> 1.0` active-state transition with custom duration in seconds.
#[inline]
pub fn active_t_with_duration(ctx: &egui::Context, id: Id, active: bool, duration_secs: f32) -> f32 {
    if !animations_enabled(ctx) || is_screenshot_mode(ctx) || !is_window_visible(ctx) {
        return if active { 1.0 } else { 0.0 };
    }
    ease_out_cubic(ctx.animate_bool_with_time(id, active, duration_secs))
}

/// Smooth `0.0 -> 1.0` toggle transition (~140ms, eased).
#[inline]
pub fn toggle_t(ctx: &egui::Context, id: Id, on: bool) -> f32 {
    active_t(ctx, id, on)
}

/// Tactile press scale (`1.0` at rest -> `0.94` while pointer is pressed down).
#[inline]
pub fn press_scale(ctx: &egui::Context, id: Id, pressed: bool) -> f32 {
    let t = if !animations_enabled(ctx) || is_screenshot_mode(ctx) || !is_window_visible(ctx) {
        if pressed { 1.0 } else { 0.0 }
    } else {
        ease_out_quart(ctx.animate_bool_with_time(id, pressed, PRESS_SECS))
    };
    1.0 - (1.0 - PRESS_SCALE_DOWN) * t
}

// ============================================================================
// Playing Equalizer Indicator (`paint_playing_eq`) & Calm Breathing Accent
// ============================================================================

/// Resting low bar heights when playback is paused, unfocused, or animations are disabled.
pub const EQ_REST_HEIGHTS: [f32; 3] = [0.30, 0.56, 0.38];

/// Computes 3 organic, multi-frequency equalizer bar heights in `[0.18, 0.98]`, blended with
/// `EQ_REST_HEIGHTS` by `activity` (`0.0` = calm resting pose, `1.0` = full live motion).
pub fn eq_bar_heights(time_secs: f64, activity: f32) -> [f32; 3] {
    let a = activity.clamp(0.0, 1.0);
    if a <= 0.001 {
        return EQ_REST_HEIGHTS;
    }

    let t = time_secs as f32;
    let wave = |f1: f32, p1: f32, f2: f32, p2: f32, f3: f32, p3: f32| -> f32 {
        let s1 = (t * f1 + p1).sin() * 0.5 + 0.5;
        let s2 = (t * f2 + p2).sin() * 0.5 + 0.5;
        let s3 = (t * f3 + p3).sin() * 0.5 + 0.5;
        let raw = s1 * 0.62 + s2 * 0.26 + s3 * 0.12;
        // Gently expand contrast so bars organically reach full peaks & calm troughs.
        let shaped = ((raw - 0.5) * 1.45 + 0.5).clamp(0.0, 1.0);
        (0.20 + 0.78 * shaped).clamp(0.20, 0.98)
    };

    // Incommensurate frequencies & distinct phases so the 3 bars feel musical, never robotic.
    let live = [
        wave(4.1, 0.25, 6.9, 1.40, 11.3, 2.70),
        wave(5.0, 2.55, 8.3, 0.45, 12.7, 4.10),
        wave(3.7, 4.45, 6.1, 2.95, 10.3, 1.05),
    ];

    [
        EQ_REST_HEIGHTS[0] + (live[0] - EQ_REST_HEIGHTS[0]) * a,
        EQ_REST_HEIGHTS[1] + (live[1] - EQ_REST_HEIGHTS[1]) * a,
        EQ_REST_HEIGHTS[2] + (live[2] - EQ_REST_HEIGHTS[2]) * a,
    ]
}

/// Computes smooth equalizer activity in `[0.0, 1.0]`:
/// - `1.0` when actively playing, focused, visible, and animations enabled (or playing in screenshot mode).
/// - Smoothly settles to `0.0` over ~220ms when paused or window loses focus, then stops repainting.
/// - Snaps immediately to `0.0` when minimized/hidden or animations disabled (zero repaints).
pub fn eq_activity(ctx: &egui::Context, id: Id, is_playing: bool) -> f32 {
    let enabled = animations_enabled(ctx);
    let active = should_animate_playing_visual(ctx, is_playing, enabled);
    if !enabled {
        return 0.0;
    }
    if is_screenshot_mode(ctx) {
        return if active { 1.0 } else { 0.0 };
    }
    if !is_window_visible(ctx) {
        return 0.0;
    }
    ease_out_cubic(ctx.animate_bool_with_time(id, active, EQ_SETTLE_SECS))
}

/// Paints 3 crisp, pill-capped vertical studio equalizer bars inside `rect` using `color`.
/// Focus-gated: animates organically while playing & focused, smoothly settles to calm low
/// resting bars when paused or unfocused, and renders deterministically in `--screenshot` mode.
pub fn paint_playing_eq(
    ui: &Ui,
    rect: Rect,
    color: Color32,
    is_playing: bool,
    id_salt: impl Hash,
) {
    let id = ui.id().with(("resona_eq", id_salt));
    let activity = eq_activity(ui.ctx(), id, is_playing);
    let heights = eq_bar_heights(anim_time(ui.ctx()), activity);
    paint_eq_bars_with_heights(ui.painter(), rect, color, heights);
}

/// Low-level crisp 3-bar equalizer renderer given precomputed normalized bar heights.
pub fn paint_eq_bars_with_heights(
    painter: &Painter,
    rect: Rect,
    color: Color32,
    heights: [f32; 3],
) {
    let w = rect.width();
    let h = rect.height();
    if w <= 2.0 || h <= 2.0 {
        return;
    }

    let bar_w = (w * 0.22).clamp(2.0, 3.6);
    let gap = ((w - bar_w * 3.0) * 0.5).clamp(1.5, 3.2);
    let total_w = bar_w * 3.0 + gap * 2.0;
    let start_x = rect.center().x - total_w * 0.5;
    let bottom_y = rect.max.y;
    let cr = CornerRadius::same((bar_w * 0.5).round().max(1.0) as u8);

    for (i, frac) in heights.iter().enumerate() {
        let bar_h = (h * frac.clamp(0.16, 1.0)).max(2.2);
        let x = start_x + i as f32 * (bar_w + gap);
        let bar_rect = Rect::from_min_max(pos2(x, bottom_y - bar_h), pos2(x + bar_w, bottom_y));
        painter.rect_filled(bar_rect, cr, color);
    }
}

/// Calm ~4.2s sinusoidal breathing curve in `[0.0, 1.0]`.
#[inline]
pub fn breath_wave(time_secs: f64) -> f32 {
    let phase = ((time_secs / BREATH_PERIOD_SECS).fract() + 1.0).fract() as f32;
    let tri = if phase < 0.5 {
        phase * 2.0
    } else {
        (1.0 - phase) * 2.0
    };
    ease_in_out_sine(tri)
}

/// Focus-gated restrained breathing factor in `[0.0, 1.0]` for subtle playing artwork accent border.
/// Completely `0.0` (still) when paused, unfocused, minimized/hidden, or animations disabled.
pub fn playing_breath(ctx: &egui::Context, id: Id, is_playing: bool) -> f32 {
    let activity = eq_activity(ctx, id, is_playing);
    if activity <= 0.001 {
        return 0.0;
    }
    breath_wave(anim_time(ctx)) * activity
}

// ============================================================================
// One-Shot Tactile Like Pulse
// ============================================================================

/// Triggers a crisp 280ms one-shot pulse for `video_id` when toggled to Liked.
pub fn trigger_like_pulse(ctx: &egui::Context, video_id: &str) {
    if !animations_enabled(ctx) || is_screenshot_mode(ctx) || !is_window_visible(ctx) {
        return;
    }
    let now = Instant::now();
    ctx.data_mut(|d| {
        let list = d.get_temp_mut_or_default::<LikePulseList>(Id::new(LIKE_PULSES_KEY));
        list.entries
            .retain(|(k, ts)| k != video_id && ts.elapsed() < LIKE_PULSE_DURATION);
        if list.entries.len() >= MAX_TRACKED_PULSES {
            list.entries.remove(0);
        }
        list.entries.push((video_id.to_owned(), now));
    });
    ctx.request_repaint_after(TRANSITION_REPAINT_INTERVAL);
}

/// Returns normalized progress `t` in `(0.0, 1.0)` for an active Like pulse on `video_id`, or `None`.
pub fn sample_like_pulse(ctx: &egui::Context, video_id: &str) -> Option<f32> {
    if !animations_enabled(ctx) || is_screenshot_mode(ctx) || !is_window_visible(ctx) {
        return None;
    }
    let started = ctx.data(|d| {
        d.get_temp::<LikePulseList>(Id::new(LIKE_PULSES_KEY))
            .and_then(|list| {
                list.entries
                    .iter()
                    .find(|(k, _)| k == video_id)
                    .map(|(_, ts)| *ts)
            })
    })?;
    let elapsed = started.elapsed();
    if elapsed >= LIKE_PULSE_DURATION {
        return None;
    }
    Some((elapsed.as_secs_f32() / LIKE_PULSE_DURATION.as_secs_f32()).clamp(0.0, 1.0))
}

/// Returns `true` if any one-shot Like pulse is currently running (and prunes expired entries).
pub fn has_active_like_pulse(ctx: &egui::Context) -> bool {
    if !animations_enabled(ctx) || is_screenshot_mode(ctx) || !is_window_visible(ctx) {
        return false;
    }
    let any = ctx.data(|d| {
        d.get_temp::<LikePulseList>(Id::new(LIKE_PULSES_KEY))
            .is_some_and(|list| !list.entries.is_empty())
    });
    if !any {
        return false;
    }
    ctx.data_mut(|d| {
        let pulses = d.get_temp_mut_or_default::<LikePulseList>(Id::new(LIKE_PULSES_KEY));
        pulses
            .entries
            .retain(|(_, ts)| ts.elapsed() < LIKE_PULSE_DURATION);
        !pulses.entries.is_empty()
    })
}

/// Pure curve for the one-shot Like pulse: returns `(icon_scale, ring_radius_mult, ring_alpha_frac)`.
pub fn like_pulse_curve(t: f32) -> (f32, f32, f32) {
    let t = t.clamp(0.0, 1.0);
    // Crisp rise to 1.20x around t=0.35, then smooth settle back to 1.0x.
    let pop = if t < 0.35 {
        ease_out_cubic(t / 0.35)
    } else {
        1.0 - ease_out_cubic((t - 0.35) / 0.65)
    };
    let scale = 1.0 + 0.20 * pop;
    let ring_mult = 0.72 + 0.78 * ease_out_cubic(t);
    let ring_alpha = (1.0 - t).powi(2);
    (scale, ring_mult, ring_alpha)
}

// ============================================================================
// Album Art Load Fade-In, View Transition & Toast Curves
// ============================================================================

/// Pure helper computing album art fade-in alpha in `[0.0, 1.0]` over `ART_FADE_DURATION` (180ms).
#[inline]
pub fn art_fade_alpha_from_elapsed(
    elapsed: Duration,
    animations_enabled: bool,
    screenshot_mode: bool,
) -> f32 {
    if !animations_enabled || screenshot_mode || elapsed >= ART_FADE_DURATION {
        return 1.0;
    }
    ease_out_cubic((elapsed.as_secs_f32() / ART_FADE_DURATION.as_secs_f32()).clamp(0.0, 1.0))
}

/// Returns current fade-in alpha for a newly loaded album art texture and schedules a bounded
/// repaint until the 180ms fade finishes.
pub fn art_fade_alpha(ctx: &egui::Context, loaded_at: Instant) -> f32 {
    let enabled = animations_enabled(ctx) && is_window_visible(ctx);
    let alpha = art_fade_alpha_from_elapsed(loaded_at.elapsed(), enabled, is_screenshot_mode(ctx));
    if alpha < 0.999 {
        ctx.request_repaint_after(TRANSITION_REPAINT_INTERVAL);
    }
    alpha
}

/// Pure helper for the crisp 130ms view content transition: returns `(opacity, offset_y_px, active)`.
pub fn view_transition_state(
    elapsed: Duration,
    animations_enabled: bool,
    screenshot_mode: bool,
) -> (f32, f32, bool) {
    if !animations_enabled || screenshot_mode || elapsed >= VIEW_TRANSITION_DURATION {
        return (1.0, 0.0, false);
    }
    let raw = (elapsed.as_secs_f32() / VIEW_TRANSITION_DURATION.as_secs_f32()).clamp(0.0, 1.0);
    let t = ease_out_cubic(raw);
    let opacity = 0.18 + 0.82 * t;
    let offset_y = (1.0 - t) * 4.0;
    (opacity, offset_y, true)
}

/// Pure helper for toast notification enter (8px slide-up + fade-in) and exit (fade-out) motion.
/// Returns `(opacity, slide_y_px, animating_now)`.
pub fn toast_anim_state(
    elapsed: Duration,
    remaining: Duration,
    animations_enabled: bool,
    screenshot_mode: bool,
) -> (f32, f32, bool) {
    if !animations_enabled || screenshot_mode {
        return (1.0, 0.0, false);
    }

    let entering = elapsed < TOAST_ENTER_DURATION;
    let exiting = remaining < TOAST_EXIT_DURATION;

    let (enter_a, enter_y) = if entering {
        let t = ease_out_cubic(
            (elapsed.as_secs_f32() / TOAST_ENTER_DURATION.as_secs_f32()).clamp(0.0, 1.0),
        );
        (t, (1.0 - t) * 8.0)
    } else {
        (1.0, 0.0)
    };

    let (exit_a, exit_y) = if exiting {
        let t = ease_out_cubic(
            (remaining.as_secs_f32() / TOAST_EXIT_DURATION.as_secs_f32()).clamp(0.0, 1.0),
        );
        (t, (1.0 - t) * 4.0)
    } else {
        (1.0, 0.0)
    };

    (
        (enter_a * exit_a).clamp(0.0, 1.0),
        enter_y + exit_y,
        entering || exiting,
    )
}

// ============================================================================
// Smooth Playback Progress Interpolation
// ============================================================================

/// Smoothly interpolates playback position between discrete audio-engine snapshots so the scrub
/// bar glides fluidly while playing & focused without visible stepping or jitter.
pub struct SmoothProgress {
    track_id: Option<String>,
    anchor_ms: u64,
    anchor_at: Instant,
    display_ms: f64,
    last_sample_at: Instant,
}

impl Default for SmoothProgress {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            track_id: None,
            anchor_ms: 0,
            anchor_at: now,
            display_ms: 0.0,
            last_sample_at: now,
        }
    }
}

impl SmoothProgress {
    /// Updates anchor from an incoming engine snapshot or explicit user seek.
    pub fn on_snapshot(
        &mut self,
        track_id: Option<&str>,
        position_ms: u64,
        is_playing: bool,
        snap_immediately: bool,
        now: Instant,
    ) {
        let track_changed = self.track_id.as_deref() != track_id;
        let drift_ms = (position_ms as f64 - self.display_ms).abs();

        self.track_id = track_id.map(str::to_owned);
        self.anchor_ms = position_ms;
        self.anchor_at = now;

        if track_changed || snap_immediately || !is_playing || drift_ms > 500.0 {
            self.display_ms = position_ms as f64;
            self.last_sample_at = now;
        }
    }

    /// Samples smooth playback position in milliseconds for the current frame.
    /// When `smooth_active` is `false` (paused, unfocused, demo mode, or animations disabled),
    /// returns the exact snapshot position cleanly without extrapolation drift.
    pub fn sample_ms(
        &mut self,
        duration_ms: u64,
        is_playing: bool,
        smooth_active: bool,
        now: Instant,
    ) -> f64 {
        let clamp_max = |v: f64| -> f64 {
            if duration_ms > 0 {
                v.clamp(0.0, duration_ms as f64)
            } else {
                v.max(0.0)
            }
        };

        if !is_playing || !smooth_active {
            self.display_ms = clamp_max(self.anchor_ms as f64);
            self.last_sample_at = now;
            return self.display_ms;
        }

        let dt_ms = now
            .saturating_duration_since(self.last_sample_at)
            .as_secs_f64()
            * 1000.0;
        self.last_sample_at = now;

        let anchor_elapsed_ms = now
            .saturating_duration_since(self.anchor_at)
            .as_secs_f64()
            * 1000.0;
        // Extrapolate real clock bounded to 450ms past last snapshot (engine ticks every 250ms).
        let target_ms = clamp_max(self.anchor_ms as f64 + anchor_elapsed_ms.min(450.0));

        // Advance monotonically at 1x speed, gently blending small clock drift without jumping back.
        let advanced = self.display_ms + dt_ms.min(100.0);
        let diff = target_ms - advanced;
        let next = if diff.abs() > 350.0 {
            target_ms
        } else if diff < 0.0 && diff > -60.0 {
            // Avoid tiny backward jitter when an engine snapshot arrives slightly behind wall clock.
            self.display_ms + dt_ms.min(100.0) * 0.65
        } else {
            advanced + diff * 0.25
        };

        self.display_ms = clamp_max(next);
        self.display_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_functions_match_endpoints_and_are_monotonic() {
        assert_eq!(ease_out_cubic(-0.5), 0.0);
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert_eq!(ease_out_cubic(1.5), 1.0);
        assert!(ease_out_cubic(0.5) > 0.5);

        assert_eq!(ease_out_quart(0.0), 0.0);
        assert_eq!(ease_out_quart(1.0), 1.0);
        assert!(ease_out_quart(0.5) > ease_out_cubic(0.5));

        assert!((ease_in_out_sine(0.0) - 0.0).abs() < 1e-6);
        assert!((ease_in_out_sine(0.5) - 0.5).abs() < 1e-6);
        assert!((ease_in_out_sine(1.0) - 1.0).abs() < 1e-6);

        let mut prev_c = 0.0;
        let mut prev_q = 0.0;
        for step in 1..=20 {
            let t = step as f32 / 20.0;
            let c = ease_out_cubic(t);
            let q = ease_out_quart(t);
            assert!(c >= prev_c);
            assert!(q >= prev_q);
            prev_c = c;
            prev_q = q;
        }
    }

    #[test]
    fn focus_visibility_and_setting_strictly_gate_playing_animations() {
        // Only true when ALL four invariants hold.
        assert!(should_animate_playing_state(true, true, true, true));

        // Any single false condition MUST disable continuous playback animation.
        assert!(!should_animate_playing_state(false, true, true, true));
        assert!(!should_animate_playing_state(true, false, true, true));
        assert!(!should_animate_playing_state(true, true, false, true));
        assert!(!should_animate_playing_state(true, true, true, false));
        assert!(!should_animate_playing_state(false, false, false, false));

        // Verify egui::Context viewport focus & minimized gating directly.
        let ctx = egui::Context::default();

        // Focused + visible + playing + enabled -> animate & schedule repaints.
        let mut focused_raw = egui::RawInput {
            focused: true,
            ..Default::default()
        };
        let vp = focused_raw.viewports.entry(egui::ViewportId::ROOT).or_default();
        vp.focused = Some(true);
        vp.minimized = Some(false);
        ctx.begin_pass(focused_raw);
        sync_frame_state(&ctx, true, false, true);
        assert!(should_animate_playing(&ctx, true, true));
        assert!(should_schedule_playing_repaint(&ctx, true, true));
        assert!(!should_schedule_playing_repaint(&ctx, false, true));
        assert!(!should_schedule_playing_repaint(&ctx, true, false));
        let _ = ctx.end_pass();

        // Unfocused -> zero continuous playing animation / repaints.
        let mut unfocused_raw = egui::RawInput {
            focused: false,
            ..Default::default()
        };
        let vp = unfocused_raw.viewports.entry(egui::ViewportId::ROOT).or_default();
        vp.focused = Some(false);
        vp.minimized = Some(false);
        ctx.begin_pass(unfocused_raw);
        sync_frame_state(&ctx, true, false, true);
        assert!(!should_animate_playing(&ctx, true, true));
        assert!(!should_schedule_playing_repaint(&ctx, true, true));
        let _ = ctx.end_pass();

        // Minimized -> zero continuous playing animation / repaints & instant rest.
        let mut min_raw = egui::RawInput {
            focused: true,
            ..Default::default()
        };
        let vp = min_raw.viewports.entry(egui::ViewportId::ROOT).or_default();
        vp.focused = Some(true);
        vp.minimized = Some(true);
        ctx.begin_pass(min_raw);
        sync_frame_state(&ctx, true, false, false);
        assert!(!should_animate_playing(&ctx, true, true));
        assert!(!should_schedule_playing_repaint(&ctx, true, true));
        assert_eq!(eq_activity(&ctx, Id::new("min_eq_test"), true), 0.0);
        let _ = ctx.end_pass();
    }

    #[test]
    fn screenshot_mode_is_deterministic_and_never_schedules_playing_repaints() {
        let ctx = egui::Context::default();

        // Simulate unfocused window in --screenshot mode while playing with animations enabled.
        let mut raw = egui::RawInput {
            focused: false,
            ..Default::default()
        };
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .focused = Some(false);

        ctx.begin_pass(raw);
        sync_frame_state(&ctx, true, true, true);

        // Continuous repaint scheduling stays OFF in screenshot mode.
        assert!(!should_schedule_playing_repaint(&ctx, true, true));
        // But visual rendering shows deterministic mid-motion frame!
        assert!(should_animate_playing_visual(&ctx, true, true));
        assert_eq!(anim_time(&ctx), SCREENSHOT_ANIM_TIME);

        // Bar heights at SCREENSHOT_ANIM_TIME are distinct, expressive, and bounded.
        let bars = eq_bar_heights(anim_time(&ctx), 1.0);
        for h in bars {
            assert!((0.18..=0.98).contains(&h), "bar height out of range: {h}");
        }
        let spread = bars.into_iter().fold(0.0_f32, f32::max)
            - bars.into_iter().fold(1.0_f32, f32::min);
        assert!(
            spread > 0.25,
            "expected expressive varied bar heights in screenshot mode, got {bars:?}"
        );

        // Transitions snap cleanly to final state in screenshot mode.
        assert_eq!(
            art_fade_alpha_from_elapsed(Duration::from_millis(10), true, true),
            1.0
        );
        assert_eq!(
            view_transition_state(Duration::from_millis(20), true, true),
            (1.0, 0.0, false)
        );
        assert_eq!(
            toast_anim_state(Duration::from_millis(20), Duration::from_millis(50), true, true),
            (1.0, 0.0, false)
        );

        let _ = ctx.end_pass();
    }

    #[test]
    fn equalizer_settles_to_calm_rest_heights_at_zero_activity() {
        assert_eq!(eq_bar_heights(10.0, 0.0), EQ_REST_HEIGHTS);
        assert_eq!(eq_bar_heights(99.5, 0.0), EQ_REST_HEIGHTS);

        // Live bars vary smoothly over time.
        let a = eq_bar_heights(1.0, 1.0);
        let b = eq_bar_heights(1.3, 1.0);
        assert_ne!(a, b);
    }

    #[test]
    fn disabled_animations_snap_all_transitions_immediately() {
        assert_eq!(
            art_fade_alpha_from_elapsed(Duration::from_millis(5), false, false),
            1.0
        );
        assert_eq!(
            view_transition_state(Duration::from_millis(10), false, false),
            (1.0, 0.0, false)
        );
        assert_eq!(
            toast_anim_state(
                Duration::from_millis(10),
                Duration::from_millis(30),
                false,
                false
            ),
            (1.0, 0.0, false)
        );
    }

    #[test]
    fn view_toast_and_like_pulse_curves_behave_smoothly() {
        let (op0, dy0, act0) = view_transition_state(Duration::ZERO, true, false);
        assert!(act0);
        assert!(op0 < 0.3 && (dy0 - 4.0).abs() < 1e-4);

        let (op_end, dy_end, act_end) =
            view_transition_state(VIEW_TRANSITION_DURATION, true, false);
        assert!(!act_end);
        assert_eq!((op_end, dy_end), (1.0, 0.0));

        // Toast enters smoothly, rests without repainting, then exits smoothly.
        let (ta_in, ty_in, anim_in) =
            toast_anim_state(Duration::from_millis(40), Duration::from_secs(3), true, false);
        assert!(anim_in && ta_in > 0.0 && ta_in < 1.0 && ty_in > 0.0 && ty_in < 8.0);

        let (ta_mid, ty_mid, anim_mid) =
            toast_anim_state(Duration::from_secs(1), Duration::from_secs(2), true, false);
        assert!(!anim_mid && ta_mid == 1.0 && ty_mid == 0.0);

        let (ta_out, ty_out, anim_out) = toast_anim_state(
            Duration::from_secs(3),
            Duration::from_millis(80),
            true,
            false,
        );
        assert!(anim_out && ta_out > 0.0 && ta_out < 1.0 && ty_out > 0.0);

        // Like pulse peaks above 1.0 and settles back cleanly to 1.0 with zero ring alpha.
        let (s_peak, _, a_peak) = like_pulse_curve(0.35);
        assert!(s_peak > 1.15 && a_peak > 0.3);
        let (s_end, _, a_end) = like_pulse_curve(1.0);
        assert!((s_end - 1.0).abs() < 1e-5 && a_end < 1e-5);
    }

    #[test]
    fn smooth_progress_glides_forward_and_snaps_when_paused_or_seeked() {
        let t0 = Instant::now();
        let mut sp = SmoothProgress::default();
        sp.on_snapshot(Some("vid1"), 10_000, true, false, t0);

        // Advance smoothly over 200ms in 50ms steps without new snapshots.
        let p1 = sp.sample_ms(200_000, true, true, t0 + Duration::from_millis(50));
        let p2 = sp.sample_ms(200_000, true, true, t0 + Duration::from_millis(100));
        let p3 = sp.sample_ms(200_000, true, true, t0 + Duration::from_millis(150));
        assert!(p1 > 10_000.0 && p2 > p1 && p3 > p2);

        // Unfocused / animations disabled returns exact anchor with no drift.
        let p_static = sp.sample_ms(200_000, true, false, t0 + Duration::from_millis(200));
        assert_eq!(p_static, 10_000.0);

        // Explicit seek snaps immediately.
        sp.on_snapshot(Some("vid1"), 85_000, true, true, t0 + Duration::from_millis(250));
        let p_seek = sp.sample_ms(200_000, true, true, t0 + Duration::from_millis(250));
        assert_eq!(p_seek, 85_000.0);
    }
}

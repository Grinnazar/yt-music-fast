//! Cross-platform system tray ("hidden icons" menu) and close-to-tray controller for Resona.
//!
//! - **Linux**: Pure-Rust D-Bus StatusNotifierItem (`ksni`) running on the shared Tokio runtime
//!   with zero GTK / C-library dependencies. Automatically tracks `StatusNotifierWatcher`
//!   availability so headless sessions or desktops without a tray host degrade gracefully.
//! - **Windows**: Pure-Rust Win32 notification area icon (`tray-icon` + `muda`) hosted on a
//!   dedicated Win32 message-pump thread (`resona-tray-win`) so context menus, left/double-click
//!   restore, and live track-status updates continue working even when `eframe::App::update()`
//!   is paused while the window is hidden.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use audio_engine::AudioEngineHandle;
use raw_window_handle::RawWindowHandle;
use tokio::runtime::Handle;
use ytm_core::{AudioCommand, PlaybackSnapshot, PlaybackStatus};

use crate::theme;

/// Embedded 32×32 Resona PNG icon optimized for system trays.
const TRAY_ICON_32_PNG: &[u8] = include_bytes!("../../../assets/icons/resona-32.png");
/// Embedded 64×64 Resona PNG icon for HiDPI Linux StatusNotifier trays.
#[cfg(any(target_os = "linux", test))]
const TRAY_ICON_64_PNG: &[u8] = include_bytes!("../../../assets/icons/resona-64.png");

const MAX_STATUS_LABEL_CHARS: usize = 64;
/// Windows `NOTIFYICONDATAW.szTip` holds 128 UTF-16 code units including NUL terminator.
const MAX_TOOLTIP_UTF16_UNITS: usize = 120;

/// Outcome of evaluating a root viewport close request (`close_requested()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseDecision {
    /// Cancel close and hide the window into the system tray.
    HideToTray,
    /// Allow the window and application to close normally.
    AllowClose,
}

/// Pure decision function for root window close interception.
///
/// Close-to-tray only intercepts when enabled in settings, a live tray icon is actually
/// available to restore the window, no explicit quit was requested, and `--screenshot` mode
/// is not active.
pub fn evaluate_close_request(
    close_to_tray: bool,
    tray_available: bool,
    explicit_quit: bool,
    screenshot_active: bool,
) -> CloseDecision {
    if explicit_quit || screenshot_active || !close_to_tray || !tray_available {
        CloseDecision::AllowClose
    } else {
        CloseDecision::HideToTray
    }
}

/// Snapshot of all dynamic text & state rendered by the system tray icon and context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayViewState {
    pub status_label: String,
    pub tooltip: String,
    pub play_pause_label: &'static str,
    pub show_hide_label: &'static str,
    pub is_playing: bool,
    pub window_hidden: bool,
}

impl Default for TrayViewState {
    fn default() -> Self {
        Self::from_snapshot(&PlaybackSnapshot::default(), false)
    }
}

impl TrayViewState {
    /// Builds the tray labels and tooltip from the current audio snapshot and window visibility.
    pub fn from_snapshot(snapshot: &PlaybackSnapshot, window_hidden: bool) -> Self {
        let is_playing = matches!(
            snapshot.status,
            PlaybackStatus::Playing | PlaybackStatus::Buffering
        );
        let play_pause_label = if is_playing { "Pause" } else { "Play" };
        let show_hide_label = if window_hidden {
            "Show Resona"
        } else {
            "Hide Resona"
        };

        let raw_status = format_status_label(snapshot);
        let status_label = truncate_chars(&raw_status, MAX_STATUS_LABEL_CHARS);

        let raw_tooltip = if raw_status.starts_with("Resona") {
            raw_status
        } else {
            format!("Resona — {raw_status}")
        };
        let tooltip = truncate_utf16(&raw_tooltip, MAX_TOOLTIP_UTF16_UNITS);

        Self {
            status_label,
            tooltip,
            play_pause_label,
            show_hide_label,
            is_playing,
            window_hidden,
        }
    }

    fn with_window_hidden(&self, window_hidden: bool) -> Self {
        let mut next = self.clone();
        next.window_hidden = window_hidden;
        next.show_hide_label = if window_hidden {
            "Show Resona"
        } else {
            "Hide Resona"
        };
        next
    }
}

/// Formats the current track / playback status line before length clamping.
fn format_status_label(snapshot: &PlaybackSnapshot) -> String {
    if let Some(track) = &snapshot.current_track {
        let title = track.title.trim();
        let title = if title.is_empty() {
            "Unknown Track"
        } else {
            title
        };
        let artist = track.artists_display();
        let prefix = match snapshot.status {
            PlaybackStatus::Playing => "Playing",
            PlaybackStatus::Buffering => "Loading",
            PlaybackStatus::Paused => "Paused",
            PlaybackStatus::Stopped => "Stopped",
            PlaybackStatus::Error(_) => "Paused",
        };
        format!("{prefix}: {title} — {artist}")
    } else {
        match snapshot.status {
            PlaybackStatus::Playing => "Resona — Playing".to_owned(),
            PlaybackStatus::Buffering => "Resona — Loading…".to_owned(),
            PlaybackStatus::Paused => "Resona — Paused".to_owned(),
            PlaybackStatus::Stopped => "Resona — Ready".to_owned(),
            PlaybackStatus::Error(_) => "Resona — Playback Error".to_owned(),
        }
    }
}

/// Truncates `text` to at most `max_chars` Unicode scalar values, appending `…` if shortened.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_none() {
        prefix
    } else if max_chars == 1 {
        "…".to_owned()
    } else {
        let mut out: String = text.chars().take(max_chars - 1).collect();
        while out.ends_with(' ') {
            out.pop();
        }
        out.push('…');
        out
    }
}

/// Truncates `text` to at most `max_units` UTF-16 code units (for Win32 `NOTIFYICONDATAW.szTip`).
pub fn truncate_utf16(text: &str, max_units: usize) -> String {
    if max_units == 0 {
        return String::new();
    }
    let total_units: usize = text.chars().map(char::len_utf16).sum();
    if total_units <= max_units {
        return text.to_owned();
    }
    let limit = max_units.saturating_sub(1);
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let len = ch.len_utf16();
        if used + len > limit {
            break;
        }
        out.push(ch);
        used += len;
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out.push('…');
    out
}

/// Escapes `_` for DBusMenu (`ksni`) labels so underscores in song titles do not become mnemonics.
#[cfg(any(target_os = "linux", test))]
pub fn escape_ksni_mnemonic(text: &str) -> String {
    text.replace('_', "__")
}

/// Escapes `&` for Win32 `muda` menu labels so ampersands in song titles do not become mnemonics.
#[cfg(any(target_os = "windows", test))]
pub fn escape_win_mnemonic(text: &str) -> String {
    text.replace('&', "&&")
}

/// Decodes an embedded PNG icon to `(rgba_bytes, width, height)`, falling back to the
/// procedural Resona icon if decoding ever fails.
pub fn decode_rgba_icon(png_bytes: &[u8]) -> (Vec<u8>, u32, u32) {
    if let Ok(img) = image::load_from_memory(png_bytes) {
        let rgba = img.to_rgba8();
        let (width, height) = rgba.dimensions();
        if width > 0 && height > 0 {
            return (rgba.into_raw(), width, height);
        }
    }
    let fallback = theme::generate_app_icon();
    (fallback.rgba, fallback.width, fallback.height)
}

/// Converts packed RGBA8 pixel bytes into ARGB32 network byte order required by `ksni::Icon`.
#[cfg(any(target_os = "linux", test))]
pub fn rgba_to_argb_network_order(rgba: &[u8]) -> Vec<u8> {
    let (pixels, _) = rgba.as_chunks::<4>();
    let mut argb = Vec::with_capacity(pixels.len() * 4);
    for &[r, g, b, a] in pixels {
        argb.extend_from_slice(&[a, r, g, b]);
    }
    argb
}

/// High-level commands triggered by interacting with the system tray icon or menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    ShowWindow,
    HideWindow,
    ToggleWindow,
    TogglePlayPause,
    NextTrack,
    PrevTrack,
    Quit,
}

/// Platform-aware handle for showing, hiding, focusing, and closing the main viewport
/// even when `eframe::App::update()` is paused while hidden.
#[derive(Clone)]
pub struct WindowWakeTarget {
    ctx: egui::Context,
    is_wayland: bool,
    #[cfg(target_os = "windows")]
    hwnd: Option<isize>,
}

impl WindowWakeTarget {
    pub fn from_raw_handle(ctx: egui::Context, raw: Option<RawWindowHandle>) -> Self {
        let is_wayland = matches!(raw, Some(RawWindowHandle::Wayland(_)));
        #[cfg(target_os = "windows")]
        let hwnd = match raw {
            Some(RawWindowHandle::Win32(h)) => Some(h.hwnd.get()),
            _ => None,
        };
        Self {
            ctx,
            is_wayland,
            #[cfg(target_os = "windows")]
            hwnd,
        }
    }

    /// Reliably restores, unminimizes, focuses, and repaints the main window from any thread.
    pub fn show_and_focus(&self) {
        // Queue egui viewport commands so winit's internal window flags & ViewportInfo stay synced.
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::Visible(true));
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        if self.is_wayland {
            // Triggers xdg_activation_v1::activate in winit's Wayland backend to raise the surface.
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                    egui::UserAttentionType::Informational,
                ));
        }
        self.ctx.request_repaint();

        // On Windows, a hidden HWND (!WS_VISIBLE) ignores RDW_INTERNALPAINT, so winit will not
        // deliver WM_PAINT / RedrawRequested until the HWND is made visible directly via Win32.
        #[cfg(target_os = "windows")]
        if let Some(raw_hwnd) = self.hwnd {
            use windows_sys::Win32::Foundation::HWND;
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                BringWindowToTop, IsIconic, PostMessageW, SetForegroundWindow, ShowWindow,
                SW_RESTORE, SW_SHOW, WM_PAINT,
            };
            let hwnd = raw_hwnd as HWND;
            unsafe {
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                } else {
                    ShowWindow(hwnd, SW_SHOW);
                }
                BringWindowToTop(hwnd);
                SetForegroundWindow(hwnd);
                PostMessageW(hwnd, WM_PAINT, 0, 0);
            }
        }
    }

    /// Hides the main window into the system tray without terminating the application.
    pub fn hide_window(&self) {
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::Visible(false));
        if self.is_wayland {
            // winit 0.30's Wayland Window::set_visible(false) is a no-op; minimize instead.
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        self.ctx.request_repaint();
    }

    /// Requests a full application close, waking hidden windows cleanly on Windows and Linux.
    pub fn request_close(&self) {
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        self.ctx.request_repaint();

        // On Windows, post WM_CLOSE followed by WM_PAINT (FIFO queued) so winit receives
        // CloseRequested + RedrawRequested even when the HWND is hidden (!WS_VISIBLE).
        #[cfg(target_os = "windows")]
        if let Some(raw_hwnd) = self.hwnd {
            use windows_sys::Win32::Foundation::HWND;
            use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE, WM_PAINT};
            let hwnd = raw_hwnd as HWND;
            unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
                PostMessageW(hwnd, WM_PAINT, 0, 0);
            }
        }
    }
}

/// Shared atomic/thread-safe state accessed by the tray backend, audio bridge, and UI thread.
#[derive(Clone)]
struct TrayShared {
    wake: WindowWakeTarget,
    engine: AudioEngineHandle,
    window_hidden: Arc<AtomicBool>,
    window_minimized: Arc<AtomicBool>,
    explicit_quit: Arc<AtomicBool>,
    tray_available: Arc<AtomicBool>,
    shutdown_requested: Arc<AtomicBool>,
    last_hide_instant: Arc<Mutex<Option<Instant>>>,
    last_state: Arc<Mutex<TrayViewState>>,
    enable_quit_watchdog: bool,
}

impl TrayShared {
    fn is_window_away(&self) -> bool {
        self.window_hidden.load(Ordering::SeqCst) || self.window_minimized.load(Ordering::SeqCst)
    }

    fn record_hidden(&self, hidden: bool) {
        let mut guard = self
            .last_hide_instant
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = hidden.then(Instant::now);
    }

    fn update_cached_visibility(&self, hidden: bool) -> TrayViewState {
        let mut guard = self.last_state.lock().unwrap_or_else(|e| e.into_inner());
        let next = guard.with_window_hidden(hidden);
        *guard = next.clone();
        next
    }
}

/// Dispatches a `TrayCommand` immediately from any background tray thread without depending
/// on `eframe::App::update()` being actively scheduled.
///
/// Returns `Some(updated_view_state)` when window visibility changed so the caller can
/// immediately refresh the `"Show Resona"` / `"Hide Resona"` menu label.
fn dispatch_tray_command(cmd: TrayCommand, shared: &TrayShared) -> Option<TrayViewState> {
    match cmd {
        TrayCommand::ShowWindow => {
            shared.window_hidden.store(false, Ordering::SeqCst);
            shared.window_minimized.store(false, Ordering::SeqCst);
            shared.record_hidden(false);
            let next = shared.update_cached_visibility(false);
            shared.wake.show_and_focus();
            Some(next)
        }
        TrayCommand::HideWindow => {
            shared.window_hidden.store(true, Ordering::SeqCst);
            shared.record_hidden(true);
            let next = shared.update_cached_visibility(true);
            shared.wake.hide_window();
            Some(next)
        }
        TrayCommand::ToggleWindow => {
            if shared.is_window_away() {
                dispatch_tray_command(TrayCommand::ShowWindow, shared)
            } else {
                dispatch_tray_command(TrayCommand::HideWindow, shared)
            }
        }
        TrayCommand::TogglePlayPause => {
            shared.engine.send(AudioCommand::TogglePlayPause);
            None
        }
        TrayCommand::NextTrack => {
            shared.engine.send(AudioCommand::Next);
            None
        }
        TrayCommand::PrevTrack => {
            shared.engine.send(AudioCommand::Prev);
            None
        }
        TrayCommand::Quit => {
            shared.explicit_quit.store(true, Ordering::SeqCst);
            let was_away = shared.is_window_away();
            shared.wake.request_close();

            // Safety net for compositors (e.g. occluded Wayland surfaces) that defer redraws
            // on hidden/minimized windows: if clean eframe teardown hasn't exited within 1.5s,
            // shut down audio cleanly and exit without hanging.
            if was_away && shared.enable_quit_watchdog {
                let engine = shared.engine.clone();
                let shutdown_requested = shared.shutdown_requested.clone();
                let _ = std::thread::Builder::new()
                    .name("resona-quit-watchdog".to_owned())
                    .spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(1500));
                        if !shutdown_requested.load(Ordering::SeqCst) {
                            tracing::warn!(
                                "hidden window did not complete eframe shutdown in time; forcing clean exit"
                            );
                            engine.send(AudioCommand::Shutdown);
                            std::thread::sleep(std::time::Duration::from_millis(150));
                            std::process::exit(0);
                        }
                    });
            }
            None
        }
    }
}

/// Backend handle for pushing state updates and clean shutdown.
#[derive(Clone)]
enum TrayBackend {
    Disabled,
    #[cfg(target_os = "linux")]
    Linux {
        tx: tokio::sync::mpsc::UnboundedSender<linux::LinuxTrayMsg>,
    },
    #[cfg(target_os = "windows")]
    Windows {
        thread_id: u32,
        pending_state: Arc<Mutex<Option<TrayViewState>>>,
        shutdown_flag: Arc<AtomicBool>,
        shutdown_done: Arc<(Mutex<bool>, std::sync::Condvar)>,
    },
}

/// Cloneable, thread-safe controller for the Resona system tray icon & menu.
///
/// Shared between `YtMusicApp` (UI thread) and the Tokio audio wake bridge so tray metadata
/// stays live even while the main window is hidden.
#[derive(Clone)]
pub struct TrayController {
    shared: TrayShared,
    backend: TrayBackend,
}

impl TrayController {
    /// Creates a no-op disabled tray controller (used in `--screenshot` mode, headless CI,
    /// or when the OS has no tray host available).
    pub fn disabled(
        wake: WindowWakeTarget,
        engine: AudioEngineHandle,
        initial_snapshot: &PlaybackSnapshot,
        window_hidden: Arc<AtomicBool>,
        window_minimized: Arc<AtomicBool>,
        explicit_quit: Arc<AtomicBool>,
    ) -> Self {
        let initial_state = TrayViewState::from_snapshot(
            initial_snapshot,
            window_hidden.load(Ordering::Relaxed) || window_minimized.load(Ordering::Relaxed),
        );
        Self {
            shared: TrayShared {
                wake,
                engine,
                window_hidden,
                window_minimized,
                explicit_quit,
                tray_available: Arc::new(AtomicBool::new(false)),
                shutdown_requested: Arc::new(AtomicBool::new(false)),
                last_hide_instant: Arc::new(Mutex::new(None)),
                last_state: Arc::new(Mutex::new(initial_state)),
                enable_quit_watchdog: false,
            },
            backend: TrayBackend::Disabled,
        }
    }

    /// Spawns the platform-native system tray icon if `enabled` is true and a tray environment
    /// is available. Never panics if the desktop has no tray daemon — degrades gracefully.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        rt_handle: &Handle,
        wake: WindowWakeTarget,
        engine: AudioEngineHandle,
        initial_snapshot: &PlaybackSnapshot,
        window_hidden: Arc<AtomicBool>,
        window_minimized: Arc<AtomicBool>,
        explicit_quit: Arc<AtomicBool>,
        enabled: bool,
    ) -> Self {
        if !enabled {
            tracing::debug!("system tray disabled for ephemeral/screenshot mode");
            return Self::disabled(
                wake,
                engine,
                initial_snapshot,
                window_hidden,
                window_minimized,
                explicit_quit,
            );
        }

        let initial_state = TrayViewState::from_snapshot(
            initial_snapshot,
            window_hidden.load(Ordering::Relaxed) || window_minimized.load(Ordering::Relaxed),
        );
        let shared = TrayShared {
            wake,
            engine,
            window_hidden,
            window_minimized,
            explicit_quit,
            tray_available: Arc::new(AtomicBool::new(false)),
            shutdown_requested: Arc::new(AtomicBool::new(false)),
            last_hide_instant: Arc::new(Mutex::new(None)),
            last_state: Arc::new(Mutex::new(initial_state.clone())),
            enable_quit_watchdog: true,
        };

        #[cfg(target_os = "linux")]
        let backend = linux::spawn(rt_handle, shared.clone(), initial_state);

        #[cfg(target_os = "windows")]
        let backend = {
            let _ = rt_handle;
            windows::spawn(shared.clone(), initial_state)
        };

        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let backend = {
            let _ = (rt_handle, initial_state);
            tracing::info!(
                "system tray not implemented for this target OS; continuing without tray"
            );
            TrayBackend::Disabled
        };

        Self { shared, backend }
    }

    /// Returns true if a live OS tray icon is registered and able to restore the window.
    pub fn is_available(&self) -> bool {
        self.shared.tray_available.load(Ordering::SeqCst)
    }

    /// Accesses the platform-aware `WindowWakeTarget`.
    pub fn wake_target(&self) -> &WindowWakeTarget {
        &self.shared.wake
    }

    /// Restores, unminimizes, and focuses the main window from any thread (used by the
    /// single-instance activation listener), immediately clearing `window_hidden`/`window_minimized`
    /// and refreshing the tray menu label even when `eframe::App::update()` is paused.
    pub fn show_and_focus_window(&self) {
        if let Some(next) = dispatch_tray_command(TrayCommand::ShowWindow, &self.shared) {
            self.push_state_to_backend(next);
        }
    }

    /// Marks the window as hidden to tray and stamps the hide timestamp so UI reconciliation
    /// ignores transient frames before the OS finishes hiding the window.
    pub fn mark_window_hidden(&self, snapshot: &PlaybackSnapshot) {
        self.shared.window_hidden.store(true, Ordering::SeqCst);
        self.shared.record_hidden(true);
        self.sync_from_snapshot(snapshot);
    }

    /// Clears the hidden flag (e.g. when the user restores the window via dock/taskbar/Alt+Tab).
    pub fn mark_window_shown(&self, snapshot: &PlaybackSnapshot) {
        self.shared.window_hidden.store(false, Ordering::SeqCst);
        self.shared.record_hidden(false);
        self.sync_from_snapshot(snapshot);
    }

    /// Returns how long ago the window was hidden via close-to-tray or the tray menu, if hidden.
    pub fn elapsed_since_hide(&self) -> Option<Duration> {
        self.shared
            .last_hide_instant
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|t| t.elapsed())
    }

    /// Updates tray menu labels and tooltip from `snapshot` and current window visibility.
    ///
    /// Deduplicated: no OS / D-Bus calls are issued unless a visible tray field changed
    /// (so 4 Hz `position_ms` ticks incur zero tray overhead).
    pub fn sync_from_snapshot(&self, snapshot: &PlaybackSnapshot) {
        if matches!(self.backend, TrayBackend::Disabled) {
            return;
        }
        let away = self.shared.is_window_away();
        let next = TrayViewState::from_snapshot(snapshot, away);
        {
            let mut guard = self
                .shared
                .last_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if *guard == next {
                return;
            }
            *guard = next.clone();
        }
        self.push_state_to_backend(next);
    }

    fn push_state_to_backend(&self, state: TrayViewState) {
        match &self.backend {
            TrayBackend::Disabled => {}
            #[cfg(target_os = "linux")]
            TrayBackend::Linux { tx } => {
                let _ = tx.send(linux::LinuxTrayMsg::Sync(state));
            }
            #[cfg(target_os = "windows")]
            TrayBackend::Windows {
                thread_id,
                pending_state,
                ..
            } => {
                *pending_state.lock().unwrap_or_else(|e| e.into_inner()) = Some(state);
                windows::wake_tray_thread(*thread_id);
            }
        }
    }

    /// Cleanly removes the system tray icon and stops background tray tasks/threads.
    pub fn shutdown(&self) {
        if self.shared.shutdown_requested.swap(true, Ordering::SeqCst) {
            return;
        }
        self.shared.tray_available.store(false, Ordering::SeqCst);
        match &self.backend {
            TrayBackend::Disabled => {}
            #[cfg(target_os = "linux")]
            TrayBackend::Linux { tx } => {
                let _ = tx.send(linux::LinuxTrayMsg::Shutdown);
            }
            #[cfg(target_os = "windows")]
            TrayBackend::Windows {
                thread_id,
                shutdown_flag,
                shutdown_done,
                ..
            } => {
                shutdown_flag.store(true, Ordering::SeqCst);
                windows::wake_tray_thread(*thread_id);
                // Wait briefly for Shell_NotifyIconW(NIM_DELETE) on the owning thread so
                // eframe's `process::exit(0)` does not leave a stale ghost tray icon behind.
                let (lock, cvar) = &**shutdown_done;
                let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                if !*guard {
                    let _ = cvar.wait_timeout(guard, Duration::from_millis(500));
                }
            }
        }
    }
}

// ============================================================================
// Linux Backend: Pure-Rust D-Bus StatusNotifierItem (`ksni` + `tokio`)
// ============================================================================

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use ksni::menu::StandardItem;
    use ksni::{MenuItem, OfflineReason, ToolTip, Tray, TrayMethods};
    use tokio::sync::mpsc;

    pub(super) enum LinuxTrayMsg {
        Sync(TrayViewState),
        Shutdown,
    }

    struct ResonaKsniTray {
        shared: TrayShared,
        state: TrayViewState,
        icons: Vec<ksni::Icon>,
    }

    impl Tray for ResonaKsniTray {
        // Left-click calls `activate()` to restore & focus Resona; right-click opens context menu.
        const MENU_ON_ACTIVATE: bool = false;

        fn id(&self) -> String {
            "resona".to_owned()
        }

        fn category(&self) -> ksni::Category {
            ksni::Category::ApplicationStatus
        }

        fn title(&self) -> String {
            "Resona".to_owned()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            self.icons.clone()
        }

        fn tool_tip(&self) -> ToolTip {
            ToolTip {
                icon_pixmap: self.icons.clone(),
                title: "Resona".to_owned(),
                description: self.state.tooltip.clone(),
                ..Default::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            if let Some(next) = dispatch_tray_command(TrayCommand::ShowWindow, &self.shared) {
                self.state = next;
            }
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            vec![
                StandardItem {
                    label: escape_ksni_mnemonic(self.state.show_hide_label),
                    activate: Box::new(|this: &mut Self| {
                        if let Some(next) =
                            dispatch_tray_command(TrayCommand::ToggleWindow, &this.shared)
                        {
                            this.state = next;
                        }
                    }),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                StandardItem {
                    label: escape_ksni_mnemonic(&self.state.status_label),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: escape_ksni_mnemonic(self.state.play_pause_label),
                    activate: Box::new(|this: &mut Self| {
                        dispatch_tray_command(TrayCommand::TogglePlayPause, &this.shared);
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Next Track".to_owned(),
                    activate: Box::new(|this: &mut Self| {
                        dispatch_tray_command(TrayCommand::NextTrack, &this.shared);
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Previous Track".to_owned(),
                    activate: Box::new(|this: &mut Self| {
                        dispatch_tray_command(TrayCommand::PrevTrack, &this.shared);
                    }),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                StandardItem {
                    label: "Quit Resona".to_owned(),
                    activate: Box::new(|this: &mut Self| {
                        dispatch_tray_command(TrayCommand::Quit, &this.shared);
                    }),
                    ..Default::default()
                }
                .into(),
            ]
        }

        fn watcher_online(&self) {
            self.shared.tray_available.store(true, Ordering::SeqCst);
            tracing::info!("Linux StatusNotifierWatcher online; system tray active");
        }

        fn watcher_offline(&self, reason: OfflineReason) -> bool {
            self.shared.tray_available.store(false, Ordering::SeqCst);
            tracing::info!(
                ?reason,
                "Linux StatusNotifierWatcher unavailable; close-to-tray disabled until a tray host appears"
            );
            // Keep service alive so if a tray extension/panel starts later it registers automatically.
            true
        }
    }

    pub(super) fn spawn(
        rt_handle: &Handle,
        shared: TrayShared,
        initial_state: TrayViewState,
    ) -> TrayBackend {
        if !has_linux_session_dbus() {
            tracing::info!("D-Bus session bus unavailable; Linux system tray disabled");
            return TrayBackend::Disabled;
        }

        let (tx, mut rx) = mpsc::unbounded_channel::<LinuxTrayMsg>();
        let icons = build_ksni_icons();

        rt_handle.spawn(async move {
            // Assume watcher is online until `watcher_offline()` or a D-Bus error says otherwise.
            // `ksni` invokes `watcher_offline()` synchronously during `spawn()` if no watcher exists.
            shared.tray_available.store(true, Ordering::SeqCst);

            let tray = ResonaKsniTray {
                shared: shared.clone(),
                state: initial_state,
                icons,
            };

            let spawn_res = tokio::time::timeout(
                Duration::from_secs(5),
                tray.assume_sni_available(true)
                    .disable_dbus_name(is_linux_sandboxed())
                    .spawn(),
            )
            .await;

            let handle = match spawn_res {
                Ok(Ok(handle)) => {
                    tracing::info!(
                        available = shared.tray_available.load(Ordering::SeqCst),
                        "Linux ksni system tray service initialized"
                    );
                    handle
                }
                Ok(Err(err)) => {
                    shared.tray_available.store(false, Ordering::SeqCst);
                    tracing::warn!(
                        error = %err,
                        "failed to initialize Linux system tray; continuing without tray"
                    );
                    return;
                }
                Err(_) => {
                    shared.tray_available.store(false, Ordering::SeqCst);
                    tracing::warn!(
                        "timed out initializing Linux system tray over D-Bus; continuing without tray"
                    );
                    return;
                }
            };

            // Reconcile any state update that arrived while D-Bus registration was completing.
            let latest = shared
                .last_state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let _ = handle.update(move |t| t.state = latest).await;

            while let Some(msg) = rx.recv().await {
                match msg {
                    LinuxTrayMsg::Sync(next) => {
                        let _ = handle.update(move |t| t.state = next).await;
                    }
                    LinuxTrayMsg::Shutdown => {
                        handle.shutdown().await;
                        break;
                    }
                }
            }
        });

        TrayBackend::Linux { tx }
    }

    fn build_ksni_icons() -> Vec<ksni::Icon> {
        let mut icons = Vec::with_capacity(2);
        for png in [TRAY_ICON_32_PNG, TRAY_ICON_64_PNG] {
            let (rgba, width, height) = decode_rgba_icon(png);
            icons.push(ksni::Icon {
                width: width as i32,
                height: height as i32,
                data: rgba_to_argb_network_order(&rgba),
            });
        }
        icons
    }

    fn has_linux_session_dbus() -> bool {
        if let Some(addr) = std::env::var_os("DBUS_SESSION_BUS_ADDRESS") {
            return !addr.is_empty();
        }
        if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
            if std::path::Path::new(&runtime_dir).join("bus").exists() {
                return true;
            }
        }
        false
    }

    fn is_linux_sandboxed() -> bool {
        if std::path::Path::new("/.flatpak-info").exists() {
            return true;
        }
        std::env::var_os("SNAP").is_some()
    }
}

// ============================================================================
// Windows Backend: Pure Win32 `tray-icon` + `muda` on dedicated message thread
// ============================================================================

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use std::sync::mpsc as std_mpsc;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon as TrayIconImage, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, PeekMessageW, PostThreadMessageW, TranslateMessage, MSG,
        PM_NOREMOVE, WM_APP, WM_USER,
    };

    const WM_APP_TRAY_SYNC: u32 = WM_APP + 1;

    const ID_SHOW_HIDE: &str = "resona.show_hide";
    const ID_STATUS: &str = "resona.status";
    const ID_PLAY_PAUSE: &str = "resona.play_pause";
    const ID_NEXT: &str = "resona.next";
    const ID_PREV: &str = "resona.prev";
    const ID_QUIT: &str = "resona.quit";

    pub(super) fn wake_tray_thread(thread_id: u32) {
        unsafe {
            PostThreadMessageW(thread_id, WM_APP_TRAY_SYNC, 0, 0);
        }
    }

    pub(super) fn spawn(shared: TrayShared, initial_state: TrayViewState) -> TrayBackend {
        let pending_state: Arc<Mutex<Option<TrayViewState>>> = Arc::new(Mutex::new(None));
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let shutdown_done = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let (ready_tx, ready_rx) = std_mpsc::sync_channel::<Result<u32, String>>(1);

        let thread_shared = shared.clone();
        let thread_pending = pending_state.clone();
        let thread_shutdown = shutdown_flag.clone();
        let thread_done = shutdown_done.clone();

        let spawn_result = std::thread::Builder::new()
            .name("resona-tray-win".to_owned())
            .spawn(move || {
                run_win_tray_thread(
                    thread_shared,
                    initial_state,
                    thread_pending,
                    thread_shutdown,
                    thread_done,
                    ready_tx,
                );
            });

        if let Err(err) = spawn_result {
            tracing::warn!(error = %err, "failed to spawn Windows tray thread; continuing without tray");
            return TrayBackend::Disabled;
        }

        match ready_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(thread_id)) => {
                shared.tray_available.store(true, Ordering::SeqCst);
                tracing::info!("Windows system tray initialized");
                TrayBackend::Windows {
                    thread_id,
                    pending_state,
                    shutdown_flag,
                    shutdown_done,
                }
            }
            Ok(Err(err)) => {
                tracing::warn!(error = %err, "failed to initialize Windows system tray; continuing without tray");
                TrayBackend::Disabled
            }
            Err(_) => {
                tracing::warn!("timed out waiting for Windows system tray thread; continuing without tray");
                TrayBackend::Disabled
            }
        }
    }

    fn run_win_tray_thread(
        shared: TrayShared,
        initial_state: TrayViewState,
        pending_state: Arc<Mutex<Option<TrayViewState>>>,
        shutdown_flag: Arc<AtomicBool>,
        shutdown_done: Arc<(Mutex<bool>, std::sync::Condvar)>,
        ready_tx: std_mpsc::SyncSender<Result<u32, String>>,
    ) {
        let thread_id = unsafe { GetCurrentThreadId() };

        // Force Windows to materialize this thread's message queue before signaling ready_tx
        // so subsequent PostThreadMessageW calls never race against queue creation.
        let mut init_msg: MSG = unsafe { std::mem::zeroed() };
        unsafe {
            PeekMessageW(&mut init_msg, std::ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
        }

        let (rgba, width, height) = decode_rgba_icon(TRAY_ICON_32_PNG);
        let win_icon = match TrayIconImage::from_rgba(rgba, width, height) {
            Ok(icon) => icon,
            Err(err) => {
                let _ = ready_tx.send(Err(format!("failed to create tray icon image: {err}")));
                return;
            }
        };

        let show_hide_item =
            MenuItem::with_id(ID_SHOW_HIDE, initial_state.show_hide_label, true, None);
        let status_item = MenuItem::with_id(
            ID_STATUS,
            escape_win_mnemonic(&initial_state.status_label),
            false,
            None,
        );
        let play_pause_item =
            MenuItem::with_id(ID_PLAY_PAUSE, initial_state.play_pause_label, true, None);
        let next_item = MenuItem::with_id(ID_NEXT, "Next Track", true, None);
        let prev_item = MenuItem::with_id(ID_PREV, "Previous Track", true, None);
        let quit_item = MenuItem::with_id(ID_QUIT, "Quit Resona", true, None);
        let sep_top = PredefinedMenuItem::separator();
        let sep_bottom = PredefinedMenuItem::separator();

        let menu = match Menu::with_items(&[
            &show_hide_item,
            &sep_top,
            &status_item,
            &play_pause_item,
            &next_item,
            &prev_item,
            &sep_bottom,
            &quit_item,
        ]) {
            Ok(menu) => menu,
            Err(err) => {
                let _ = ready_tx.send(Err(format!("failed to build tray menu: {err}")));
                return;
            }
        };

        let tray = match TrayIconBuilder::new()
            .with_id("resona")
            .with_tooltip(&initial_state.tooltip)
            .with_icon(win_icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_menu_on_right_click(true)
            .build()
        {
            Ok(tray) => tray,
            Err(err) => {
                let _ = ready_tx.send(Err(format!("failed to create Windows tray icon: {err}")));
                return;
            }
        };

        // Install immediate callbacks so clicks and menu selections fire directly inside WndProc
        // even while the eframe window is hidden.
        let icon_shared = shared.clone();
        let icon_pending = pending_state.clone();
        let icon_shutdown = shutdown_flag.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if icon_shutdown.load(Ordering::SeqCst) {
                return;
            }
            let activate = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            );
            if activate {
                if let Some(next) = dispatch_tray_command(TrayCommand::ShowWindow, &icon_shared) {
                    *icon_pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(next);
                    wake_tray_thread(thread_id);
                }
            }
        }));

        let menu_shared = shared.clone();
        let menu_pending = pending_state.clone();
        let menu_shutdown = shutdown_flag.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if menu_shutdown.load(Ordering::SeqCst) {
                return;
            }
            let cmd = match event.id.0.as_str() {
                ID_SHOW_HIDE => TrayCommand::ToggleWindow,
                ID_PLAY_PAUSE => TrayCommand::TogglePlayPause,
                ID_NEXT => TrayCommand::NextTrack,
                ID_PREV => TrayCommand::PrevTrack,
                ID_QUIT => TrayCommand::Quit,
                _ => return,
            };
            if let Some(next) = dispatch_tray_command(cmd, &menu_shared) {
                *menu_pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(next);
                wake_tray_thread(thread_id);
            }
        })));

        let _ = ready_tx.send(Ok(thread_id));

        let mut msg: MSG = unsafe { std::mem::zeroed() };
        loop {
            if let Some(next) = pending_state.lock().unwrap_or_else(|e| e.into_inner()).take() {
                apply_win_menu_state(
                    &tray,
                    &show_hide_item,
                    &status_item,
                    &play_pause_item,
                    &next,
                );
            }
            if shutdown_flag.load(Ordering::SeqCst) {
                break;
            }

            let ret = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
            if ret <= 0 {
                break;
            }
            if msg.message == WM_APP_TRAY_SYNC {
                continue;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        MenuEvent::set_event_handler(None);
        drop(tray);
        let (lock, cvar) = &*shutdown_done;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cvar.notify_all();
    }

    fn apply_win_menu_state(
        tray: &tray_icon::TrayIcon,
        show_hide_item: &MenuItem,
        status_item: &MenuItem,
        play_pause_item: &MenuItem,
        state: &TrayViewState,
    ) {
        show_hide_item.set_text(state.show_hide_label);
        status_item.set_text(escape_win_mnemonic(&state.status_label));
        play_pause_item.set_text(state.play_pause_label);
        let _ = tray.set_tooltip(Some(&state.tooltip));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::Pin;
    use ytm_core::{AudioStreamInfo, StreamResolver, Track, YtmError};

    struct DummyResolver;
    impl StreamResolver for DummyResolver {
        fn resolve_stream<'a>(
            &'a self,
            _video_id: &'a str,
            _force_refresh: bool,
        ) -> Pin<Box<dyn Future<Output = Result<AudioStreamInfo, YtmError>> + Send + 'a>> {
            Box::pin(async { Err(YtmError::StreamUnavailable("test".to_owned())) })
        }
    }

    fn sample_track(title: &str, artist: &str) -> Track {
        Track {
            video_id: "vid123".to_owned(),
            title: title.to_owned(),
            artists: vec![artist.to_owned()],
            ..Track::default()
        }
    }

    #[test]
    fn tray_view_state_formats_all_playback_states() {
        let mut snap = PlaybackSnapshot::default();
        let idle = TrayViewState::from_snapshot(&snap, false);
        assert_eq!(idle.status_label, "Resona — Ready");
        assert_eq!(idle.tooltip, "Resona — Ready");
        assert_eq!(idle.play_pause_label, "Play");
        assert_eq!(idle.show_hide_label, "Hide Resona");
        assert!(!idle.is_playing);
        assert!(!idle.window_hidden);

        snap.status = PlaybackStatus::Paused;
        let paused_empty = TrayViewState::from_snapshot(&snap, true);
        assert_eq!(paused_empty.status_label, "Resona — Paused");
        assert_eq!(paused_empty.show_hide_label, "Show Resona");
        assert_eq!(paused_empty.play_pause_label, "Play");

        snap.current_track = Some(sample_track("Midnight Horizon", "Nora Vance"));
        snap.status = PlaybackStatus::Playing;
        let playing = TrayViewState::from_snapshot(&snap, true);
        assert_eq!(playing.status_label, "Playing: Midnight Horizon — Nora Vance");
        assert_eq!(
            playing.tooltip,
            "Resona — Playing: Midnight Horizon — Nora Vance"
        );
        assert_eq!(playing.play_pause_label, "Pause");
        assert_eq!(playing.show_hide_label, "Show Resona");
        assert!(playing.is_playing);

        snap.status = PlaybackStatus::Buffering;
        let buffering = TrayViewState::from_snapshot(&snap, false);
        assert_eq!(
            buffering.status_label,
            "Loading: Midnight Horizon — Nora Vance"
        );
        assert_eq!(buffering.play_pause_label, "Pause");
        assert!(buffering.is_playing);

        snap.status = PlaybackStatus::Paused;
        let paused_track = TrayViewState::from_snapshot(&snap, false);
        assert_eq!(
            paused_track.status_label,
            "Paused: Midnight Horizon — Nora Vance"
        );
        assert_eq!(paused_track.play_pause_label, "Play");
        assert!(!paused_track.is_playing);
    }

    #[test]
    fn tray_view_state_truncates_long_unicode_titles_and_tooltips() {
        let long_title = "✨ ".to_owned() + &"Very Long Symphonic Movement ".repeat(6);
        let snap = PlaybackSnapshot {
            status: PlaybackStatus::Playing,
            current_track: Some(sample_track(&long_title, "Orchestra Collective")),
            ..PlaybackSnapshot::default()
        };

        let view = TrayViewState::from_snapshot(&snap, false);
        assert!(view.status_label.chars().count() <= MAX_STATUS_LABEL_CHARS);
        assert!(view.status_label.ends_with('…'));

        let utf16_len: usize = view.tooltip.chars().map(char::len_utf16).sum();
        assert!(utf16_len <= MAX_TOOLTIP_UTF16_UNITS);
        assert!(view.tooltip.ends_with('…'));
    }

    #[test]
    fn mnemonic_escaping_preserves_literal_characters() {
        assert_eq!(
            escape_ksni_mnemonic("Playing: Lo_Fi_Beats — DJ_Test"),
            "Playing: Lo__Fi__Beats — DJ__Test"
        );
        assert_eq!(
            escape_win_mnemonic("Playing: Simon & Garfunkel — Bridge"),
            "Playing: Simon && Garfunkel — Bridge"
        );
    }

    #[test]
    fn close_request_decision_matrix_handles_all_cases() {
        // Only hides when close_to_tray && tray_available && !explicit_quit && !screenshot_active.
        assert_eq!(
            evaluate_close_request(true, true, false, false),
            CloseDecision::HideToTray
        );

        // Explicit quit (Ctrl+Q, Quit Resona menu, updater relaunch) ALWAYS closes.
        assert_eq!(
            evaluate_close_request(true, true, true, false),
            CloseDecision::AllowClose
        );

        // Setting disabled -> normal close.
        assert_eq!(
            evaluate_close_request(false, true, false, false),
            CloseDecision::AllowClose
        );

        // Headless / no tray daemon -> normal close so the user is never stranded.
        assert_eq!(
            evaluate_close_request(true, false, false, false),
            CloseDecision::AllowClose
        );

        // `--screenshot` mode -> always allow close.
        assert_eq!(
            evaluate_close_request(true, true, false, true),
            CloseDecision::AllowClose
        );
    }

    #[test]
    fn embedded_tray_icons_decode_and_convert_to_argb_network_order() {
        let (rgba32, w32, h32) = decode_rgba_icon(TRAY_ICON_32_PNG);
        assert_eq!((w32, h32), (32, 32));
        assert_eq!(rgba32.len(), 32 * 32 * 4);

        let (rgba64, w64, h64) = decode_rgba_icon(TRAY_ICON_64_PNG);
        assert_eq!((w64, h64), (64, 64));
        assert_eq!(rgba64.len(), 64 * 64 * 4);

        let sample_rgba = [0x11u8, 0x22, 0x33, 0xAA, 0x44, 0x55, 0x66, 0xFF];
        assert_eq!(
            rgba_to_argb_network_order(&sample_rgba),
            vec![0xAA, 0x11, 0x22, 0x33, 0xFF, 0x44, 0x55, 0x66]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tray_commands_toggle_visibility_quit_and_drive_audio_engine_while_hidden() {
        let (engine, mut snap_rx, _evt_rx) =
            AudioEngineHandle::spawn(Handle::current(), Arc::new(DummyResolver), None)
                .expect("spawn audio engine");

        let ctx = egui::Context::default();
        let wake = WindowWakeTarget::from_raw_handle(ctx, None);
        let window_hidden = Arc::new(AtomicBool::new(false));
        let window_minimized = Arc::new(AtomicBool::new(false));
        let explicit_quit = Arc::new(AtomicBool::new(false));

        let controller = TrayController::disabled(
            wake,
            engine.clone(),
            &PlaybackSnapshot::default(),
            window_hidden.clone(),
            window_minimized.clone(),
            explicit_quit.clone(),
        );
        assert!(!controller.is_available());

        // Hide via ToggleWindow when visible.
        let hidden_state = dispatch_tray_command(TrayCommand::ToggleWindow, &controller.shared)
            .expect("visibility changed");
        assert!(window_hidden.load(Ordering::SeqCst));
        assert!(hidden_state.window_hidden);
        assert_eq!(hidden_state.show_hide_label, "Show Resona");

        // While hidden, playback commands go directly to AudioEngineHandle without any UI update().
        engine.send(AudioCommand::Enqueue(sample_track("Track A", "Artist A")));
        engine.send(AudioCommand::Enqueue(sample_track("Track B", "Artist B")));
        dispatch_tray_command(TrayCommand::NextTrack, &controller.shared);

        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                snap_rx.changed().await.expect("watch open");
                let snap = snap_rx.borrow().clone();
                if snap.current_track.as_ref().map(|t| t.title.as_str()) == Some("Track A") {
                    break;
                }
            }
        })
        .await
        .expect("NextTrack from hidden tray should advance engine directly");

        // Show via ShowWindow (left-click / tray activate) clears both hidden and minimized flags.
        window_minimized.store(true, Ordering::SeqCst);
        let shown_state = dispatch_tray_command(TrayCommand::ShowWindow, &controller.shared)
            .expect("visibility changed");
        assert!(!window_hidden.load(Ordering::SeqCst));
        assert!(!window_minimized.load(Ordering::SeqCst));
        assert!(!shown_state.window_hidden);
        assert_eq!(shown_state.show_hide_label, "Hide Resona");

        // External single-instance wakeup (`show_and_focus_window`) restores from both hidden and minimized.
        window_hidden.store(true, Ordering::SeqCst);
        window_minimized.store(true, Ordering::SeqCst);
        controller.show_and_focus_window();
        assert!(!window_hidden.load(Ordering::SeqCst));
        assert!(!window_minimized.load(Ordering::SeqCst));

        // Quit sets explicit_quit flag cleanly.
        assert!(!explicit_quit.load(Ordering::SeqCst));
        dispatch_tray_command(TrayCommand::Quit, &controller.shared);
        assert!(explicit_quit.load(Ordering::SeqCst));

        // Disabled controller sync + shutdown are safe no-ops.
        controller.sync_from_snapshot(&snap_rx.borrow().clone());
        controller.shutdown();
        engine.send(AudioCommand::Shutdown);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn spawn_disabled_mode_and_hide_timestamp_lifecycle_are_safe() {
        let (engine, snap_rx, _evt_rx) =
            AudioEngineHandle::spawn(Handle::current(), Arc::new(DummyResolver), None)
                .expect("spawn audio engine");

        let ctx = egui::Context::default();
        let wake = WindowWakeTarget::from_raw_handle(ctx, None);
        let window_hidden = Arc::new(AtomicBool::new(false));
        let window_minimized = Arc::new(AtomicBool::new(false));
        let explicit_quit = Arc::new(AtomicBool::new(false));

        let controller = TrayController::spawn(
            &Handle::current(),
            wake,
            engine.clone(),
            &snap_rx.borrow().clone(),
            window_hidden.clone(),
            window_minimized,
            explicit_quit,
            false,
        );
        assert!(!controller.is_available());
        assert!(controller.elapsed_since_hide().is_none());

        let snap = snap_rx.borrow().clone();
        controller.mark_window_hidden(&snap);
        assert!(window_hidden.load(Ordering::SeqCst));
        assert!(controller.elapsed_since_hide().is_some());

        controller.mark_window_shown(&snap);
        assert!(!window_hidden.load(Ordering::SeqCst));
        assert!(controller.elapsed_since_hide().is_none());

        controller.shutdown();
        engine.send(AudioCommand::Shutdown);
    }
}

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use raw_window_handle::RawWindowHandle;
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};
use tokio::sync::{mpsc, watch};
use tracing::{debug, warn};
use ytm_core::{AudioCommand, PlaybackSnapshot, PlaybackStatus};

const DEFAULT_SEEK_STEP_MS: u64 = 10_000;
static MPRIS_INSTANCE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
struct TrackMetaKey {
    video_id: String,
    title: String,
    artist: String,
    album: Option<String>,
    cover_url: Option<String>,
    duration_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReportedStatus {
    Stopped,
    Playing,
    Paused,
}

/// Cross-platform OS media controls bridge (Linux MPRIS via pure-Rust `zbus`; Windows SMTC via `HWND`).
///
/// Degrades gracefully (logs a warning and becomes a zero-cost no-op) if D-Bus or `HWND` is unavailable.
pub struct OsMediaControls {
    controls: Option<MediaControls>,
    last_track: Option<TrackMetaKey>,
    last_status: Option<ReportedStatus>,
    last_position_ms: u64,
    #[cfg(target_os = "linux")]
    last_volume_bits: Option<u32>,
}

impl OsMediaControls {
    pub fn disabled() -> Self {
        Self {
            controls: None,
            last_track: None,
            last_status: None,
            last_position_ms: 0,
            #[cfg(target_os = "linux")]
            last_volume_bits: None,
        }
    }

    pub fn new(
        window_handle: Option<RawWindowHandle>,
        cmd_tx: mpsc::UnboundedSender<AudioCommand>,
        snapshot_rx: watch::Receiver<PlaybackSnapshot>,
    ) -> Self {
        #[cfg(target_os = "linux")]
        let _ = window_handle;

        #[cfg(target_os = "linux")]
        if !has_linux_session_dbus() {
            warn!("D-Bus session bus unavailable; Linux MPRIS media controls disabled");
            return Self::disabled();
        }

        #[cfg(target_os = "windows")]
        let hwnd = match window_handle {
            Some(RawWindowHandle::Win32(h)) => Some(h.hwnd.get() as *mut std::ffi::c_void),
            _ => None,
        };

        #[cfg(target_os = "windows")]
        if hwnd.is_none() {
            warn!("Windows HWND unavailable; SMTC media controls disabled");
            return Self::disabled();
        }

        #[cfg(not(target_os = "windows"))]
        let hwnd: Option<*mut std::ffi::c_void> = None;

        // MPRIS2 spec recommends unique instance suffixes so multiple instances/tests never clash.
        let instance_id = MPRIS_INSTANCE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dbus_name = format!("yt_music_fast.instance{}_{}", std::process::id(), instance_id);

        let config = PlatformConfig {
            dbus_name: &dbus_name,
            display_name: "YT Music Fast",
            hwnd,
        };

        let mut controls = match MediaControls::new(config) {
            Ok(c) => c,
            Err(err) => {
                warn!(error = %err, "failed to initialize OS media controls; continuing without them");
                return Self::disabled();
            }
        };

        if let Err(err) = controls.attach(move |event| {
            handle_media_event(event, &cmd_tx, &snapshot_rx);
        }) {
            warn!(error = %err, "failed to attach OS media controls handler; continuing without them");
            return Self::disabled();
        }

        debug!(dbus_name = %dbus_name, "OS media controls attached");
        Self {
            controls: Some(controls),
            last_track: None,
            last_status: None,
            last_position_ms: 0,
            #[cfg(target_os = "linux")]
            last_volume_bits: None,
        }
    }

    /// Synchronizes OS media metadata, playback state, and timeline position with `snapshot`.
    pub fn sync(&mut self, snapshot: &PlaybackSnapshot, force_position: bool) {
        if self.controls.is_none() {
            return;
        }

        // 1. Metadata update only when track identity or metadata fields change.
        let current_key = snapshot.current_track.as_ref().map(|t| TrackMetaKey {
            video_id: t.video_id.clone(),
            title: t.title.clone(),
            artist: t.artists_display(),
            album: t.album.clone(),
            cover_url: t.thumbnail_url.clone(),
            duration_ms: snapshot.duration_ms,
        });

        let track_changed = current_key != self.last_track;
        if track_changed {
            let meta_result = if let Some(controls) = self.controls.as_mut() {
                if let Some(ref key) = current_key {
                    let duration = (key.duration_ms > 0).then(|| Duration::from_millis(key.duration_ms));
                    controls.set_metadata(MediaMetadata {
                        title: Some(key.title.as_str()),
                        artist: Some(key.artist.as_str()),
                        album: key.album.as_deref(),
                        cover_url: key.cover_url.as_deref(),
                        duration,
                    })
                } else {
                    controls.set_metadata(MediaMetadata::default())
                }
            } else {
                Ok(())
            };

            if let Err(err) = meta_result {
                warn!(error = %err, "OS media controls set_metadata failed; disabling");
                self.controls = None;
                return;
            }
            self.last_track = current_key;
        }

        // 2. Playback status & position update on state changes, seeks, or track changes.
        let reported_status = match snapshot.status {
            PlaybackStatus::Playing | PlaybackStatus::Buffering => ReportedStatus::Playing,
            PlaybackStatus::Paused => ReportedStatus::Paused,
            PlaybackStatus::Stopped | PlaybackStatus::Error(_) => ReportedStatus::Stopped,
        };

        let pos_jumped = snapshot.position_ms.abs_diff(self.last_position_ms) > 1_500;
        let status_changed = self.last_status != Some(reported_status);

        if status_changed || track_changed || force_position || pos_jumped {
            let progress = Some(MediaPosition(Duration::from_millis(snapshot.position_ms)));
            let playback = match reported_status {
                ReportedStatus::Playing => MediaPlayback::Playing { progress },
                ReportedStatus::Paused => MediaPlayback::Paused { progress },
                ReportedStatus::Stopped => MediaPlayback::Stopped,
            };

            if let Some(controls) = self.controls.as_mut() {
                if let Err(err) = controls.set_playback(playback) {
                    warn!(error = %err, "OS media controls set_playback failed; disabling");
                    self.controls = None;
                    return;
                }
            }
            self.last_status = Some(reported_status);
            self.last_position_ms = snapshot.position_ms;
        }

        // 3. MPRIS volume synchronization (Linux only).
        #[cfg(target_os = "linux")]
        {
            let eff_vol = if snapshot.muted {
                0.0f32
            } else {
                snapshot.volume.clamp(0.0, 1.0)
            };
            let bits = eff_vol.to_bits();
            if self.last_volume_bits != Some(bits) {
                if let Some(controls) = self.controls.as_mut() {
                    if let Err(err) = controls.set_volume(eff_vol as f64) {
                        warn!(error = %err, "MPRIS set_volume failed; disabling");
                        self.controls = None;
                        return;
                    }
                }
                self.last_volume_bits = Some(bits);
            }
        }
    }

    pub fn shutdown(&mut self) {
        if let Some(mut controls) = self.controls.take() {
            let _ = controls.set_playback(MediaPlayback::Stopped);
            let _ = controls.detach();
        }
    }
}

fn handle_media_event(
    event: MediaControlEvent,
    cmd_tx: &mpsc::UnboundedSender<AudioCommand>,
    snapshot_rx: &watch::Receiver<PlaybackSnapshot>,
) {
    let cmd = match event {
        MediaControlEvent::Play => Some(AudioCommand::Play),
        MediaControlEvent::Pause => Some(AudioCommand::Pause),
        MediaControlEvent::Toggle => Some(AudioCommand::TogglePlayPause),
        MediaControlEvent::Next => Some(AudioCommand::Next),
        MediaControlEvent::Previous => Some(AudioCommand::Prev),
        MediaControlEvent::Stop => Some(AudioCommand::Stop),
        MediaControlEvent::SetPosition(MediaPosition(dur)) => {
            Some(AudioCommand::SeekMs(dur.as_millis() as u64))
        }
        MediaControlEvent::Seek(direction) => {
            Some(relative_seek_cmd(direction, DEFAULT_SEEK_STEP_MS, snapshot_rx))
        }
        MediaControlEvent::SeekBy(direction, delta) => Some(relative_seek_cmd(
            direction,
            delta.as_millis() as u64,
            snapshot_rx,
        )),
        MediaControlEvent::SetVolume(vol) => {
            Some(AudioCommand::SetVolume((vol as f32).clamp(0.0, 1.0)))
        }
        MediaControlEvent::Quit => Some(AudioCommand::Shutdown),
        _ => None,
    };

    if let Some(cmd) = cmd {
        let _ = cmd_tx.send(cmd);
    }
}

fn relative_seek_cmd(
    direction: SeekDirection,
    delta_ms: u64,
    snapshot_rx: &watch::Receiver<PlaybackSnapshot>,
) -> AudioCommand {
    let snap = snapshot_rx.borrow();
    let target = match direction {
        SeekDirection::Forward => {
            let next = snap.position_ms.saturating_add(delta_ms);
            if snap.duration_ms > 0 {
                next.min(snap.duration_ms)
            } else {
                next
            }
        }
        SeekDirection::Backward => snap.position_ms.saturating_sub(delta_ms),
    };
    AudioCommand::SeekMs(target)
}

#[cfg(target_os = "linux")]
fn has_linux_session_dbus() -> bool {
    if let Some(addr) = std::env::var_os("DBUS_SESSION_BUS_ADDRESS") {
        if !addr.is_empty() {
            return true;
        }
    }
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        let bus_path = std::path::Path::new(&runtime_dir).join("bus");
        if bus_path.exists() {
            return true;
        }
    }
    false
}

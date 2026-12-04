use std::future::Future;
use std::pin::Pin;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Rating state for a YouTube Music track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LikeStatus {
    Liked,
    Disliked,
    #[default]
    Indifferent,
}

/// Clickable reference to a YouTube Music artist (with optional `UC...` channel browse ID).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ArtistRef {
    pub name: String,
    pub browse_id: Option<String>,
}

/// Summary card for an artist in search results or related-artists shelves.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ArtistSummary {
    pub browse_id: String,
    pub name: String,
    pub subtitle: String,
    pub thumbnail_url: Option<String>,
}

/// Full Artist page payload (`UC...` browse endpoint).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ArtistDetail {
    pub browse_id: String,
    pub name: String,
    pub description: Option<String>,
    pub subscribers: Option<String>,
    pub thumbnail_url: Option<String>,
    pub banner_url: Option<String>,
    pub top_songs: Vec<Track>,
    pub top_songs_browse_id: Option<String>,
    pub albums: Vec<PlaylistSummary>,
    pub singles: Vec<PlaylistSummary>,
    pub related_artists: Vec<ArtistSummary>,
}

/// Core metadata for a playable YouTube Music track.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Track {
    pub video_id: String,
    pub title: String,
    pub artists: Vec<String>,
    #[serde(default)]
    pub artist_refs: Vec<ArtistRef>,
    pub album: Option<String>,
    pub duration_secs: Option<u64>,
    pub thumbnail_url: Option<String>,
    pub like_status: LikeStatus,
    pub playlist_id: Option<String>,
    pub set_video_id: Option<String>,
}

impl Track {
    /// Human-readable comma-separated artists label.
    pub fn artists_display(&self) -> String {
        if self.artists.is_empty() {
            "Unknown Artist".to_string()
        } else {
            self.artists.join(", ")
        }
    }

    /// Returns clickable artist references when available, falling back to plain artist names.
    pub fn artist_links(&self) -> Vec<ArtistRef> {
        if !self.artist_refs.is_empty() {
            self.artist_refs.clone()
        } else {
            self.artists
                .iter()
                .map(|name| ArtistRef {
                    name: name.clone(),
                    browse_id: None,
                })
                .collect()
        }
    }

    /// Formatted duration string (`m:ss` or `h:mm:ss`), or `--:--` if unknown.
    pub fn duration_display(&self) -> String {
        self.duration_secs
            .map(format_duration)
            .unwrap_or_else(|| "--:--".to_string())
    }
}

/// Summary card for a playlist or album in feeds, library, and search results.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub browse_id: String,
    pub playlist_id: String,
    pub title: String,
    pub subtitle: String,
    pub track_count: Option<String>,
    pub thumbnail_url: Option<String>,
    #[serde(default)]
    pub artist_refs: Vec<ArtistRef>,
}

/// Full playlist / album / liked-songs page payload.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PlaylistDetail {
    pub browse_id: String,
    pub title: String,
    pub subtitle: String,
    pub description: Option<String>,
    pub thumbnail_url: Option<String>,
    pub tracks: Vec<Track>,
    pub continuation: Option<String>,
}

/// An item displayed inside a Home / Explore / Top-Result shelf.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HomeItem {
    Track(Track),
    Playlist(PlaylistSummary),
}

/// A titled horizontal shelf on the Home or Explore page.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HomeSection {
    pub title: String,
    pub items: Vec<HomeItem>,
}

/// Paginated Home or Explore feed.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HomeFeed {
    pub sections: Vec<HomeSection>,
    pub continuation: Option<String>,
}

/// Search category filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SearchFilter {
    #[default]
    All,
    Songs,
    Playlists,
    Albums,
    Artists,
}

/// Aggregated YouTube Music search results.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SearchResults {
    pub top_result: Option<HomeItem>,
    #[serde(default)]
    pub top_artist: Option<ArtistSummary>,
    pub tracks: Vec<Track>,
    pub playlists: Vec<PlaylistSummary>,
    #[serde(default)]
    pub artists: Vec<ArtistSummary>,
}

/// Signed-in Google / YouTube Music account profile summary.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AccountInfo {
    pub name: String,
    pub handle: Option<String>,
    pub avatar_url: Option<String>,
}

/// Persisted user-provided browser session data (`session.json`, `0o600` on Unix).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionData {
    pub cookie: String,
    pub auth_user: String,
    pub page_id: Option<String>,
    pub account: Option<AccountInfo>,
}

/// Resolved direct playable audio stream metadata from InnerTube `/player`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AudioStreamInfo {
    pub url: String,
    pub user_agent: String,
    pub mime_type: String,
    pub itag: u32,
    pub content_length: Option<u64>,
    pub duration_ms: Option<u64>,
    pub bitrate: Option<u32>,
    pub init_range: Option<(u64, u64)>,
    pub index_range: Option<(u64, u64)>,
    pub client_name: String,
}

/// Response from InnerTube `/next` for radio queue, lyrics browse ID, and active track rating.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NextQueue {
    pub tracks: Vec<Track>,
    pub lyrics_browse_id: Option<String>,
    pub like_status: Option<LikeStatus>,
}

/// A single timed karaoke lyric line.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LyricLine {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// Origin of fetched lyrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricsSource {
    YouTubeMusic,
    LrcLib,
    PlainFallback,
}

/// Lyrics payload for the currently playing track.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Lyrics {
    Synced {
        lines: Vec<LyricLine>,
        source: LyricsSource,
    },
    Plain {
        text: String,
        source: LyricsSource,
    },
    Instrumental,
    #[default]
    Unavailable,
}

impl Lyrics {
    /// Returns the index of the active synced lyric line for `pos_ms`, if any.
    pub fn active_line_index(&self, pos_ms: u64) -> Option<usize> {
        let Lyrics::Synced { lines, .. } = self else {
            return None;
        };
        if lines.is_empty() {
            return None;
        }
        let idx = lines.partition_point(|l| l.start_ms <= pos_ms);
        idx.checked_sub(1)
    }
}

/// Preferred streaming audio quality tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AudioQuality {
    /// Best balanced default (256 kbps AAC when available, otherwise 128 kbps AAC).
    #[default]
    Auto,
    /// Prefer highest available playable bitrate (256 kbps+ AAC).
    High,
    /// Bandwidth-saving stream (~128 kbps AAC, avoiding larger 256 kbps streams).
    Normal,
}

impl AudioQuality {
    pub const ALL: &'static [Self] = &[Self::Auto, Self::High, Self::Normal];

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::High => "High",
            Self::Normal => "Normal",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Auto => "Balanced default (up to 256 kbps AAC)",
            Self::High => "Highest available bitrate (256 kbps AAC+)",
            Self::Normal => "Bandwidth saver (~128 kbps AAC)",
        }
    }

    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Auto => 0,
            Self::High => 1,
            Self::Normal => 2,
        }
    }

    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::High,
            2 => Self::Normal,
            _ => Self::Auto,
        }
    }
}

/// Queue repeat behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    /// Advances `Off -> All -> One -> Off`.
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

/// High-level audio playback status.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PlaybackStatus {
    #[default]
    Stopped,
    Buffering,
    Playing,
    Paused,
    Error(String),
}

/// Immutable snapshot published by `audio-engine` over `tokio::sync::watch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackSnapshot {
    pub status: PlaybackStatus,
    pub current_track: Option<Track>,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub volume: f32,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub queue: Vec<Track>,
    pub queue_index: Option<usize>,
    pub buffered_bytes: usize,
}

impl Default for PlaybackSnapshot {
    fn default() -> Self {
        Self {
            status: PlaybackStatus::Stopped,
            current_track: None,
            position_ms: 0,
            duration_ms: 0,
            volume: 0.85,
            muted: false,
            shuffle: false,
            repeat: RepeatMode::Off,
            queue: Vec::new(),
            queue_index: None,
            buffered_bytes: 0,
        }
    }
}

/// Commands sent from `ui-app` or OS media keys to `audio-engine`.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioCommand {
    PlayTrack {
        track: Track,
        queue: Vec<Track>,
        index: usize,
    },
    PlayQueueIndex(usize),
    Enqueue(Track),
    PlayNext(Track),
    TogglePlayPause,
    Play,
    Pause,
    Stop,
    Next,
    Prev,
    SeekMs(u64),
    SetVolume(f32),
    ToggleMute,
    ToggleShuffle,
    CycleRepeat,
    ClearQueue,
    UpdateCurrentTrackMeta(Track),
    Shutdown,
}

/// Discrete events broadcast from `audio-engine` to subscribers.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioEvent {
    Snapshot(PlaybackSnapshot),
    TrackChanged(Option<Track>),
    StatusChanged(PlaybackStatus),
    Error(String),
}

/// Unified workspace error type.
#[derive(Debug, Error)]
pub enum YtmError {
    #[error("authentication required: {0}")]
    AuthRequired(String),
    #[error("invalid authentication input: {0}")]
    InvalidAuth(String),
    #[error("network error: {0}")]
    Network(String),
    #[error("HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("API error: {0}")]
    Api(String),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("stream unavailable: {0}")]
    StreamUnavailable(String),
    #[error("audio error: {0}")]
    Audio(String),
    #[error("I/O error: {0}")]
    Io(String),
    #[error("not implemented: {0}")]
    NotImplemented(String),
}

impl From<std::io::Error> for YtmError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

/// Decouples `audio-engine` from `ytm-api` so the engine can resolve and refresh stream URLs.
pub trait StreamResolver: Send + Sync {
    fn resolve_stream<'a>(
        &'a self,
        video_id: &'a str,
        force_refresh: bool,
    ) -> Pin<Box<dyn Future<Output = Result<AudioStreamInfo, YtmError>> + Send + 'a>>;
}

/// Formats seconds as `m:ss` (or `h:mm:ss` for durations >= 1 hour).
pub fn format_duration(secs: u64) -> String {
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    let rem_secs = secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{rem_secs:02}")
    } else {
        format!("{mins}:{rem_secs:02}")
    }
}

/// Formats milliseconds as `m:ss` (or `h:mm:ss` for durations >= 1 hour).
pub fn format_ms(ms: u64) -> String {
    format_duration(ms / 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(0), "0:00");
        assert_eq!(format_duration(65), "1:05");
        assert_eq!(format_duration(3661), "1:01:01");
        assert_eq!(format_ms(125_999), "2:05");
    }

    #[test]
    fn finds_active_lyric_line() {
        let lyrics = Lyrics::Synced {
            source: LyricsSource::YouTubeMusic,
            lines: vec![
                LyricLine {
                    start_ms: 1000,
                    end_ms: 3000,
                    text: "line 1".into(),
                },
                LyricLine {
                    start_ms: 3000,
                    end_ms: 6000,
                    text: "line 2".into(),
                },
            ],
        };
        assert_eq!(lyrics.active_line_index(500), None);
        assert_eq!(lyrics.active_line_index(1000), Some(0));
        assert_eq!(lyrics.active_line_index(2999), Some(0));
        assert_eq!(lyrics.active_line_index(3000), Some(1));
        assert_eq!(lyrics.active_line_index(9999), Some(1));
    }

    #[test]
    fn track_artist_links_uses_refs_or_falls_back_to_names() {
        let with_refs = Track {
            artists: vec!["Daft Punk".into(), "Pharrell Williams".into()],
            artist_refs: vec![
                ArtistRef {
                    name: "Daft Punk".into(),
                    browse_id: Some("UCRr1xG_2WIDs18a6cIiCxeA".into()),
                },
                ArtistRef {
                    name: "Pharrell Williams".into(),
                    browse_id: None,
                },
            ],
            ..Track::default()
        };
        assert_eq!(with_refs.artist_links(), with_refs.artist_refs);

        let fallback = Track {
            artists: vec!["Solo Artist".into()],
            ..Track::default()
        };
        assert_eq!(
            fallback.artist_links(),
            vec![ArtistRef {
                name: "Solo Artist".into(),
                browse_id: None,
            }]
        );
    }
}

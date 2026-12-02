use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use audio_engine::AudioEngineHandle;
use egui::{Align2, CornerRadius, Frame, Margin, RichText, Stroke, Vec2};
use tokio::runtime::Handle;
use tokio::sync::{broadcast, mpsc, watch};
use ytm_api::YtmClient;
use ytm_core::{
    AccountInfo, AudioCommand, AudioEvent, HomeFeed, HomeItem, LikeStatus, Lyrics, NextQueue,
    PlaybackSnapshot, PlaybackStatus, PlaylistDetail, PlaylistSummary, SearchFilter, SearchResults,
    Track,
};

use crate::art_cache::ArtCache;
use crate::demo::{DemoView, build_demo_seed};
use crate::theme;
use crate::views;

/// CLI configuration options parsed in `main.rs`.
#[derive(Debug, Clone, Default)]
pub struct CliOptions {
    pub screenshot: Option<PathBuf>,
    pub demo_view: Option<DemoView>,
}

/// Top-level workspace navigation destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Discover,
    LikedSongs,
    Playlists,
    Search,
    Karaoke,
}

/// Discover sub-mode switcher (`Home` vs `Explore`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoverMode {
    Home,
    Explore,
}

/// All user actions produced by view modules and dispatched centrally by `YtMusicApp`.
#[derive(Debug, Clone)]
pub enum UiAction {
    Navigate(NavTab),
    SwitchDiscover(DiscoverMode),
    RefreshDiscover,
    LoadMoreDiscover,
    RefreshLiked,
    LoadMoreLiked,
    RefreshPlaylists,
    OpenPlaylist {
        summary: PlaylistSummary,
        return_to: NavTab,
    },
    ClosePlaylistDetail,
    LoadMorePlaylistDetail,
    SubmitSearch,
    SetSearchFilter(SearchFilter),
    PlayTrack {
        track: Track,
        queue: Vec<Track>,
        index: usize,
    },
    PlayTrackWithRadio(Track),
    ShufflePlayTracks(Vec<Track>),
    PlayQueueIndex(usize),
    PlayNext(Track),
    Enqueue(Track),
    TogglePlayPause,
    NextTrack,
    PrevTrack,
    SeekMs(u64),
    SetVolume(f32),
    ToggleMute,
    ToggleShuffle,
    CycleRepeat,
    ClearQueue,
    RateTrack {
        video_id: String,
        target: LikeStatus,
    },
    OpenAuthModal,
    CloseAuthModal,
    SubmitSignIn(String),
    SignOut,
    ToggleKaraokePanel,
    OpenFullKaraoke,
    ToggleQueueDrawer,
    AdjustLyricsOffset(i64),
    ResetLyricsOffset,
    DismissToast,
}

/// Background Tokio task completion messages delivered back to the UI thread.
enum AsyncResult {
    SessionLoaded(Result<Option<AccountInfo>, String>),
    SignedIn(Result<AccountInfo, String>),
    SignedOut(Result<(), String>),
    HomeLoaded {
        mode: DiscoverMode,
        append: bool,
        result: Result<HomeFeed, String>,
    },
    LikedLoaded {
        append: bool,
        result: Result<PlaylistDetail, String>,
    },
    PlaylistsLoaded(Result<Vec<PlaylistSummary>, String>),
    PlaylistDetailLoaded {
        browse_id: String,
        append: bool,
        result: Result<PlaylistDetail, String>,
    },
    SearchLoaded {
        query: String,
        filter: SearchFilter,
        result: Result<SearchResults, String>,
    },
    NextQueueLoaded {
        video_id: String,
        result: Result<NextQueue, String>,
    },
    LyricsLoaded {
        video_id: String,
        result: Result<Lyrics, String>,
    },
    TrackRated {
        video_id: String,
        previous: LikeStatus,
        result: Result<(), String>,
    },
}

/// Interactive state for the Karaoke Lyrics view & side panel.
pub struct LyricsUiState {
    pub video_id: Option<String>,
    pub loading: bool,
    pub lyrics: Lyrics,
    pub offset_ms: i64,
    pub last_active_idx: Option<usize>,
    pub manual_scroll_until: Option<Instant>,
    pub force_resync: bool,
}

impl Default for LyricsUiState {
    fn default() -> Self {
        Self {
            video_id: None,
            loading: false,
            lyrics: Lyrics::Unavailable,
            offset_ms: 0,
            last_active_idx: None,
            manual_scroll_until: None,
            force_resync: false,
        }
    }
}

/// State for the Google Account sign-in modal.
#[derive(Default)]
pub struct AuthModalState {
    pub open: bool,
    pub input: String,
    pub submitting: bool,
    pub error: Option<String>,
}

/// State for the Playlist / Album Detail sub-view.
#[derive(Default)]
pub struct PlaylistDetailState {
    pub browse_id: Option<String>,
    pub summary_fallback: Option<PlaylistSummary>,
    pub detail: Option<PlaylistDetail>,
    pub loading: bool,
    pub loading_more: bool,
    pub error: Option<String>,
    pub return_to: Option<NavTab>,
}

/// Ephemeral toast notification displayed above the bottom player bar.
pub struct Toast {
    pub message: String,
    pub is_error: bool,
    pub suggest_sign_in: bool,
    pub expires_at: Instant,
}

/// State machine for the `--screenshot <path>` verifier hook.
struct ScreenshotState {
    path: Option<PathBuf>,
    frames_rendered: u32,
    requested: bool,
    requested_at: Option<Instant>,
    completed: bool,
}

impl ScreenshotState {
    fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            frames_rendered: 0,
            requested: false,
            requested_at: None,
            completed: false,
        }
    }

    fn is_active(&self) -> bool {
        self.path.is_some() && !self.completed
    }
}

/// Main native desktop YouTube Music application.
pub struct YtMusicApp {
    rt_handle: Handle,
    client: Arc<YtmClient>,
    engine: AudioEngineHandle,
    snapshot_rx: watch::Receiver<PlaybackSnapshot>,
    event_rx: broadcast::Receiver<AudioEvent>,
    async_tx: mpsc::UnboundedSender<AsyncResult>,
    async_rx: mpsc::UnboundedReceiver<AsyncResult>,

    pub art_cache: ArtCache,
    pub snapshot: PlaybackSnapshot,
    snapshot_pos_updated_at: Instant,
    window_minimized: Arc<AtomicBool>,
    demo_mode: bool,

    // Navigation & drawers
    pub active_tab: NavTab,
    pub discover_mode: DiscoverMode,
    pub show_karaoke_panel: bool,
    pub show_queue_drawer: bool,

    // Account state
    pub account: Option<AccountInfo>,
    pub session_loading: bool,
    pub auth_modal: AuthModalState,

    // Discover (Home & Explore)
    pub home_feed: HomeFeed,
    pub home_loading: bool,
    pub home_loading_more: bool,
    pub home_error: Option<String>,

    pub explore_feed: HomeFeed,
    pub explore_loading: bool,
    pub explore_error: Option<String>,

    // Liked songs
    pub liked_songs: Option<PlaylistDetail>,
    pub liked_loading: bool,
    pub liked_loading_more: bool,
    pub liked_error: Option<String>,

    // Playlists & Playlist Detail
    pub playlists: Vec<PlaylistSummary>,
    pub playlists_loading: bool,
    pub playlists_error: Option<String>,
    pub playlist_detail: PlaylistDetailState,

    // Search
    pub search_query: String,
    pub search_filter: SearchFilter,
    pub search_results: Option<SearchResults>,
    pub search_loading: bool,
    pub search_error: Option<String>,
    pub focus_search_input: bool,
    pub last_submitted_query: String,

    // Karaoke lyrics
    pub lyrics_state: LyricsUiState,
    last_enriched_track_id: Option<String>,
    pending_radio_for: Option<String>,

    // Player bar scrub drag state
    pub scrub_dragging_ms: Option<u64>,

    // Toast notification
    pub toast: Option<Toast>,

    // Screenshot CLI capture state
    screenshot: ScreenshotState,
}

impl YtMusicApp {
    pub fn new(
        ctx: &egui::Context,
        rt_handle: Handle,
        client: Arc<YtmClient>,
        engine: AudioEngineHandle,
        snapshot_rx: watch::Receiver<PlaybackSnapshot>,
        event_rx: broadcast::Receiver<AudioEvent>,
        cli: CliOptions,
    ) -> Self {
        let (async_tx, async_rx) = mpsc::unbounded_channel();
        let initial_snapshot = snapshot_rx.borrow().clone();
        let window_minimized = Arc::new(AtomicBool::new(false));

        // Spawn event-driven audio wake bridge so paused/idle UI wakes instantaneously
        // when the audio engine emits a snapshot or OS media key event (suppressed while minimized).
        spawn_audio_wake_bridge(
            &rt_handle,
            snapshot_rx.clone(),
            event_rx.resubscribe(),
            ctx.clone(),
            window_minimized.clone(),
        );

        let art_cache = ArtCache::new(rt_handle.clone());
        let demo_mode = cli.demo_view.is_some();

        let mut app = Self {
            rt_handle,
            client,
            engine,
            snapshot_rx,
            event_rx,
            async_tx,
            async_rx,
            art_cache,
            snapshot: initial_snapshot,
            snapshot_pos_updated_at: Instant::now(),
            window_minimized,
            demo_mode,
            active_tab: NavTab::Discover,
            discover_mode: DiscoverMode::Home,
            show_karaoke_panel: false,
            show_queue_drawer: false,
            account: None,
            session_loading: !demo_mode,
            auth_modal: AuthModalState::default(),
            home_feed: HomeFeed::default(),
            home_loading: false,
            home_loading_more: false,
            home_error: None,
            explore_feed: HomeFeed::default(),
            explore_loading: false,
            explore_error: None,
            liked_songs: None,
            liked_loading: false,
            liked_loading_more: false,
            liked_error: None,
            playlists: Vec::new(),
            playlists_loading: false,
            playlists_error: None,
            playlist_detail: PlaylistDetailState::default(),
            search_query: String::new(),
            search_filter: SearchFilter::All,
            search_results: None,
            search_loading: false,
            search_error: None,
            focus_search_input: false,
            last_submitted_query: String::new(),
            lyrics_state: LyricsUiState::default(),
            last_enriched_track_id: None,
            pending_radio_for: None,
            scrub_dragging_ms: None,
            toast: None,
            screenshot: ScreenshotState::new(cli.screenshot),
        };

        if let Some(demo_view) = cli.demo_view {
            app.apply_demo_seed(demo_view);
        } else {
            app.spawn_load_session(ctx);
            app.spawn_load_home(ctx, DiscoverMode::Home, false);
        }

        app
    }

    fn apply_demo_seed(&mut self, view: DemoView) {
        let seed = build_demo_seed();
        self.account = Some(seed.account);
        self.home_feed = seed.home_feed;
        self.explore_feed = seed.explore_feed;
        self.liked_songs = Some(seed.liked_songs);
        self.playlists = seed.playlists;
        self.search_results = Some(seed.search_results);
        self.snapshot = seed.snapshot;
        self.lyrics_state = LyricsUiState {
            video_id: self
                .snapshot
                .current_track
                .as_ref()
                .map(|t| t.video_id.clone()),
            loading: false,
            lyrics: seed.lyrics,
            offset_ms: 0,
            last_active_idx: None,
            manual_scroll_until: None,
            force_resync: true,
        };
        self.last_enriched_track_id = self
            .snapshot
            .current_track
            .as_ref()
            .map(|t| t.video_id.clone());

        match view {
            DemoView::Home => {
                self.active_tab = NavTab::Discover;
                self.discover_mode = DiscoverMode::Home;
            }
            DemoView::Liked => {
                self.active_tab = NavTab::LikedSongs;
            }
            DemoView::Playlists => {
                self.active_tab = NavTab::Playlists;
            }
            DemoView::Karaoke => {
                self.active_tab = NavTab::Karaoke;
            }
            DemoView::Auth => {
                self.active_tab = NavTab::Discover;
                self.account = None;
                self.auth_modal.open = true;
            }
        }
    }

    /// Returns interpolated live playback position in milliseconds for smooth 30 FPS karaoke sweeps.
    pub fn effective_position_ms(&self) -> u64 {
        if let Some(drag_ms) = self.scrub_dragging_ms {
            return drag_ms;
        }
        if self.demo_mode {
            return self.snapshot.position_ms;
        }
        if matches!(self.snapshot.status, PlaybackStatus::Playing) {
            let elapsed = self.snapshot_pos_updated_at.elapsed().as_millis() as u64;
            let extrapolated = self.snapshot.position_ms.saturating_add(elapsed.min(400));
            if self.snapshot.duration_ms > 0 {
                extrapolated.min(self.snapshot.duration_ms)
            } else {
                extrapolated
            }
        } else {
            self.snapshot.position_ms
        }
    }

    /// Returns true if any UI spinner or thumbnail decode is currently active.
    fn has_active_spinner(&self) -> bool {
        self.session_loading
            || self.home_loading
            || self.home_loading_more
            || self.explore_loading
            || self.liked_loading
            || self.liked_loading_more
            || self.playlists_loading
            || self.playlist_detail.loading
            || self.playlist_detail.loading_more
            || self.search_loading
            || self.lyrics_state.loading
            || self.auth_modal.submitting
            || self.art_cache.has_in_flight()
    }

    fn show_toast(&mut self, message: impl Into<String>, is_error: bool, suggest_sign_in: bool) {
        self.toast = Some(Toast {
            message: message.into(),
            is_error,
            suggest_sign_in,
            expires_at: Instant::now() + Duration::from_secs(4),
        });
    }

    // ========================================================================
    // Audio & Async Polling
    // ========================================================================

    fn sync_audio_state(&mut self, ctx: &egui::Context) {
        if !self.demo_mode && self.snapshot_rx.has_changed().unwrap_or(false) {
            let next = self.snapshot_rx.borrow_and_update().clone();
            if next.position_ms != self.snapshot.position_ms || next.status != self.snapshot.status
            {
                self.snapshot_pos_updated_at = Instant::now();
            }
            self.snapshot = next;
        }

        while let Ok(evt) = self.event_rx.try_recv() {
            if let AudioEvent::Error(msg) = evt {
                self.show_toast(format!("Playback error: {msg}"), true, false);
            }
        }

        if !self.demo_mode {
            let current_track = self.snapshot.current_track.clone();
            if let Some(track) = current_track {
                if self.last_enriched_track_id.as_deref() != Some(track.video_id.as_str()) {
                    self.last_enriched_track_id = Some(track.video_id.clone());
                    self.lyrics_state = LyricsUiState {
                        video_id: Some(track.video_id.clone()),
                        loading: true,
                        lyrics: Lyrics::Unavailable,
                        offset_ms: 0,
                        last_active_idx: None,
                        manual_scroll_until: None,
                        force_resync: true,
                    };
                    self.spawn_track_enrichment(ctx, track);
                }
            }
        }
    }

    fn drain_async_results(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.async_rx.try_recv() {
            match msg {
                AsyncResult::SessionLoaded(res) => {
                    self.session_loading = false;
                    match res {
                        Ok(Some(account)) => {
                            self.account = Some(account);
                            self.spawn_load_home(ctx, DiscoverMode::Home, false);
                            self.spawn_load_liked(ctx, false);
                            self.spawn_load_playlists(ctx);
                        }
                        Ok(None) => {
                            self.account = None;
                        }
                        Err(err) => {
                            tracing::warn!("failed loading saved session: {err}");
                        }
                    }
                }
                AsyncResult::SignedIn(res) => {
                    self.auth_modal.submitting = false;
                    match res {
                        Ok(account) => {
                            let name = account.name.clone();
                            self.account = Some(account);
                            self.auth_modal.open = false;
                            self.auth_modal.input.clear();
                            self.auth_modal.error = None;
                            self.show_toast(format!("Connected as {name}"), false, false);
                            self.spawn_load_home(ctx, DiscoverMode::Home, false);
                            self.spawn_load_liked(ctx, false);
                            self.spawn_load_playlists(ctx);
                        }
                        Err(err) => {
                            self.auth_modal.error = Some(err);
                        }
                    }
                }
                AsyncResult::SignedOut(res) => {
                    self.account = None;
                    self.liked_songs = None;
                    self.playlists.clear();
                    match res {
                        Ok(()) => self.show_toast("Signed out and cleared local session", false, false),
                        Err(err) => self.show_toast(format!("Sign out warning: {err}"), true, false),
                    }
                    self.spawn_load_home(ctx, DiscoverMode::Home, false);
                }
                AsyncResult::HomeLoaded {
                    mode,
                    append,
                    result,
                } => match mode {
                    DiscoverMode::Home => {
                        self.home_loading = false;
                        self.home_loading_more = false;
                        match result {
                            Ok(feed) => {
                                self.home_error = None;
                                if append {
                                    self.home_feed.sections.extend(feed.sections);
                                    self.home_feed.continuation = feed.continuation;
                                } else {
                                    self.home_feed = feed;
                                }
                            }
                            Err(err) => self.home_error = Some(err),
                        }
                    }
                    DiscoverMode::Explore => {
                        self.explore_loading = false;
                        match result {
                            Ok(feed) => {
                                self.explore_error = None;
                                self.explore_feed = feed;
                            }
                            Err(err) => self.explore_error = Some(err),
                        }
                    }
                },
                AsyncResult::LikedLoaded { append, result } => {
                    self.liked_loading = false;
                    self.liked_loading_more = false;
                    match result {
                        Ok(detail) => {
                            self.liked_error = None;
                            if append {
                                if let Some(existing) = self.liked_songs.as_mut() {
                                    existing.tracks.extend(detail.tracks);
                                    existing.continuation = detail.continuation;
                                } else {
                                    self.liked_songs = Some(detail);
                                }
                            } else {
                                self.liked_songs = Some(detail);
                            }
                        }
                        Err(err) => self.liked_error = Some(err),
                    }
                }
                AsyncResult::PlaylistsLoaded(result) => {
                    self.playlists_loading = false;
                    match result {
                        Ok(items) => {
                            self.playlists_error = None;
                            self.playlists = items;
                        }
                        Err(err) => self.playlists_error = Some(err),
                    }
                }
                AsyncResult::PlaylistDetailLoaded {
                    browse_id,
                    append,
                    result,
                } => {
                    if self.playlist_detail.browse_id.as_deref() != Some(browse_id.as_str()) {
                        continue;
                    }
                    self.playlist_detail.loading = false;
                    self.playlist_detail.loading_more = false;
                    match result {
                        Ok(detail) => {
                            self.playlist_detail.error = None;
                            if append {
                                if let Some(existing) = self.playlist_detail.detail.as_mut() {
                                    existing.tracks.extend(detail.tracks);
                                    existing.continuation = detail.continuation;
                                } else {
                                    self.playlist_detail.detail = Some(detail);
                                }
                            } else {
                                self.playlist_detail.detail = Some(detail);
                            }
                        }
                        Err(err) => self.playlist_detail.error = Some(err),
                    }
                }
                AsyncResult::SearchLoaded {
                    query,
                    filter,
                    result,
                } => {
                    if query != self.last_submitted_query || filter != self.search_filter {
                        continue;
                    }
                    self.search_loading = false;
                    match result {
                        Ok(results) => {
                            self.search_error = None;
                            self.search_results = Some(results);
                        }
                        Err(err) => self.search_error = Some(err),
                    }
                }
                AsyncResult::NextQueueLoaded { video_id, result } => {
                    if let Ok(next_q) = result {
                        // Sync track like status from `/next`
                        if let Some(like_status) = next_q.like_status {
                            self.apply_like_status_everywhere(&video_id, like_status);
                            if let Some(mut cur) = self.snapshot.current_track.clone() {
                                if cur.video_id == video_id {
                                    cur.like_status = like_status;
                                    self.engine.send(AudioCommand::UpdateCurrentTrackMeta(cur));
                                }
                            }
                        }
                        // Populate radio tracks when user played a standalone track
                        if self.pending_radio_for.as_deref() == Some(video_id.as_str()) {
                            self.pending_radio_for = None;
                            for radio_track in next_q.tracks {
                                if radio_track.video_id != video_id {
                                    self.engine.send(AudioCommand::Enqueue(radio_track));
                                }
                            }
                        }
                    }
                }
                AsyncResult::LyricsLoaded { video_id, result } => {
                    if self.lyrics_state.video_id.as_deref() != Some(video_id.as_str()) {
                        continue;
                    }
                    self.lyrics_state.loading = false;
                    self.lyrics_state.lyrics = result.unwrap_or(Lyrics::Unavailable);
                    self.lyrics_state.last_active_idx = None;
                    self.lyrics_state.force_resync = true;
                }
                AsyncResult::TrackRated {
                    video_id,
                    previous,
                    result,
                } => {
                    if let Err(err) = result {
                        // Roll back optimistic rating update
                        self.apply_like_status_everywhere(&video_id, previous);
                        if let Some(mut cur) = self.snapshot.current_track.clone() {
                            if cur.video_id == video_id {
                                cur.like_status = previous;
                                self.engine.send(AudioCommand::UpdateCurrentTrackMeta(cur));
                            }
                        }
                        self.show_toast(format!("Could not update rating: {err}"), true, false);
                    }
                }
            }
        }
    }

    // ========================================================================
    // Async Task Spawners
    // ========================================================================

    fn spawn_load_session(&mut self, ctx: &egui::Context) {
        self.session_loading = true;
        let client = self.client.clone();
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        self.rt_handle.spawn(async move {
            let res = client.load_saved_session().await.map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::SessionLoaded(res));
            ctx.request_repaint();
        });
    }

    fn spawn_sign_in(&mut self, ctx: &egui::Context, raw_input: String) {
        self.auth_modal.submitting = true;
        self.auth_modal.error = None;
        let client = self.client.clone();
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        self.rt_handle.spawn(async move {
            let res = client
                .sign_in_from_input(&raw_input)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::SignedIn(res));
            ctx.request_repaint();
        });
    }

    fn spawn_sign_out(&mut self, ctx: &egui::Context) {
        let client = self.client.clone();
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        self.rt_handle.spawn(async move {
            let res = client.sign_out().await.map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::SignedOut(res));
            ctx.request_repaint();
        });
    }

    fn spawn_load_home(&mut self, ctx: &egui::Context, mode: DiscoverMode, append: bool) {
        let continuation = match mode {
            DiscoverMode::Home => {
                if append {
                    let Some(c) = self.home_feed.continuation.clone() else {
                        return;
                    };
                    self.home_loading_more = true;
                    Some(c)
                } else {
                    self.home_loading = true;
                    self.home_error = None;
                    None
                }
            }
            DiscoverMode::Explore => {
                self.explore_loading = true;
                self.explore_error = None;
                None
            }
        };

        let client = self.client.clone();
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        self.rt_handle.spawn(async move {
            let res = match mode {
                DiscoverMode::Home => client.get_home(continuation.as_deref()).await,
                DiscoverMode::Explore => client.get_explore().await,
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::HomeLoaded {
                mode,
                append,
                result: res,
            });
            ctx.request_repaint();
        });
    }

    fn spawn_load_liked(&mut self, ctx: &egui::Context, append: bool) {
        let continuation = if append {
            let Some(c) = self
                .liked_songs
                .as_ref()
                .and_then(|d| d.continuation.clone())
            else {
                return;
            };
            self.liked_loading_more = true;
            Some(c)
        } else {
            self.liked_loading = true;
            self.liked_error = None;
            None
        };

        let client = self.client.clone();
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        self.rt_handle.spawn(async move {
            let res = client
                .get_liked_songs(continuation.as_deref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::LikedLoaded {
                append,
                result: res,
            });
            ctx.request_repaint();
        });
    }

    fn spawn_load_playlists(&mut self, ctx: &egui::Context) {
        self.playlists_loading = true;
        self.playlists_error = None;
        let client = self.client.clone();
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        self.rt_handle.spawn(async move {
            let res = client
                .get_library_playlists()
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::PlaylistsLoaded(res));
            ctx.request_repaint();
        });
    }

    fn spawn_load_playlist_detail(
        &mut self,
        ctx: &egui::Context,
        browse_id: String,
        append: bool,
    ) {
        let continuation = if append {
            let Some(c) = self
                .playlist_detail
                .detail
                .as_ref()
                .and_then(|d| d.continuation.clone())
            else {
                return;
            };
            self.playlist_detail.loading_more = true;
            Some(c)
        } else {
            self.playlist_detail.loading = true;
            self.playlist_detail.error = None;
            None
        };

        let client = self.client.clone();
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        self.rt_handle.spawn(async move {
            let res = client
                .get_playlist(&browse_id, continuation.as_deref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::PlaylistDetailLoaded {
                browse_id,
                append,
                result: res,
            });
            ctx.request_repaint();
        });
    }

    fn spawn_search(&mut self, ctx: &egui::Context, query: String, filter: SearchFilter) {
        let trimmed = query.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        self.last_submitted_query = trimmed.clone();
        self.search_loading = true;
        self.search_error = None;
        let client = self.client.clone();
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        self.rt_handle.spawn(async move {
            let res = client
                .search(&trimmed, filter)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::SearchLoaded {
                query: trimmed,
                filter,
                result: res,
            });
            ctx.request_repaint();
        });
    }

    fn spawn_track_enrichment(&mut self, ctx: &egui::Context, track: Track) {
        let client = self.client.clone();
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        let video_id = track.video_id.clone();
        let playlist_id = track.playlist_id.clone();

        self.rt_handle.spawn(async move {
            let next_res = client
                .get_next_queue(&video_id, playlist_id.as_deref())
                .await;
            let lyrics_browse_id = next_res
                .as_ref()
                .ok()
                .and_then(|n| n.lyrics_browse_id.clone());

            let _ = tx.send(AsyncResult::NextQueueLoaded {
                video_id: video_id.clone(),
                result: next_res.map_err(|e| e.to_string()),
            });
            ctx.request_repaint();

            let lyrics_res = client
                .get_lyrics(&track, lyrics_browse_id.as_deref())
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::LyricsLoaded {
                video_id,
                result: lyrics_res,
            });
            ctx.request_repaint();
        });
    }

    fn spawn_rate_track(
        &mut self,
        ctx: &egui::Context,
        video_id: String,
        target: LikeStatus,
        previous: LikeStatus,
    ) {
        let client = self.client.clone();
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        self.rt_handle.spawn(async move {
            let res = client
                .rate_track(&video_id, target)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::TrackRated {
                video_id,
                previous,
                result: res,
            });
            ctx.request_repaint();
        });
    }

    // ========================================================================
    // Action Dispatch
    // ========================================================================

    fn handle_actions(&mut self, ctx: &egui::Context, actions: Vec<UiAction>) {
        for action in actions {
            match action {
                UiAction::Navigate(tab) => {
                    self.active_tab = tab;
                    if tab == NavTab::Karaoke {
                        self.show_karaoke_panel = false;
                    }
                    if tab != NavTab::Playlists {
                        // Preserve playlist detail only when staying in Playlists
                        self.playlist_detail.browse_id = None;
                    }
                    if !self.demo_mode {
                        match tab {
                            NavTab::Discover => {
                                if self.home_feed.sections.is_empty() && !self.home_loading {
                                    self.spawn_load_home(ctx, DiscoverMode::Home, false);
                                }
                            }
                            NavTab::LikedSongs => {
                                if self.account.is_some()
                                    && self.liked_songs.is_none()
                                    && !self.liked_loading
                                {
                                    self.spawn_load_liked(ctx, false);
                                }
                            }
                            NavTab::Playlists => {
                                if self.account.is_some()
                                    && self.playlists.is_empty()
                                    && !self.playlists_loading
                                {
                                    self.spawn_load_playlists(ctx);
                                }
                            }
                            NavTab::Search => {
                                self.focus_search_input = true;
                            }
                            NavTab::Karaoke => {}
                        }
                    }
                }
                UiAction::SwitchDiscover(mode) => {
                    self.discover_mode = mode;
                    if !self.demo_mode {
                        match mode {
                            DiscoverMode::Home
                                if self.home_feed.sections.is_empty() && !self.home_loading =>
                            {
                                self.spawn_load_home(ctx, DiscoverMode::Home, false);
                            }
                            DiscoverMode::Explore
                                if self.explore_feed.sections.is_empty()
                                    && !self.explore_loading =>
                            {
                                self.spawn_load_home(ctx, DiscoverMode::Explore, false);
                            }
                            _ => {}
                        }
                    }
                }
                UiAction::RefreshDiscover => {
                    if !self.demo_mode {
                        self.spawn_load_home(ctx, self.discover_mode, false);
                    }
                }
                UiAction::LoadMoreDiscover => {
                    if !self.demo_mode && self.discover_mode == DiscoverMode::Home {
                        self.spawn_load_home(ctx, DiscoverMode::Home, true);
                    }
                }
                UiAction::RefreshLiked => {
                    if !self.demo_mode && self.account.is_some() {
                        self.spawn_load_liked(ctx, false);
                    }
                }
                UiAction::LoadMoreLiked => {
                    if !self.demo_mode && self.account.is_some() {
                        self.spawn_load_liked(ctx, true);
                    }
                }
                UiAction::RefreshPlaylists => {
                    if !self.demo_mode && self.account.is_some() {
                        self.spawn_load_playlists(ctx);
                    }
                }
                UiAction::OpenPlaylist { summary, return_to } => {
                    let browse_id = summary.browse_id.clone();
                    self.active_tab = NavTab::Playlists;
                    self.playlist_detail = PlaylistDetailState {
                        browse_id: Some(browse_id.clone()),
                        summary_fallback: Some(summary.clone()),
                        detail: if self.demo_mode {
                            Some(PlaylistDetail {
                                browse_id: browse_id.clone(),
                                title: summary.title.clone(),
                                subtitle: summary.subtitle.clone(),
                                description: Some(
                                    "Studio demo playlist preview with full track controls."
                                        .to_owned(),
                                ),
                                thumbnail_url: summary.thumbnail_url.clone(),
                                tracks: self
                                    .liked_songs
                                    .as_ref()
                                    .map(|l| l.tracks.clone())
                                    .unwrap_or_default(),
                                continuation: None,
                            })
                        } else {
                            None
                        },
                        loading: !self.demo_mode,
                        loading_more: false,
                        error: None,
                        return_to: Some(return_to),
                    };
                    if !self.demo_mode {
                        self.spawn_load_playlist_detail(ctx, browse_id, false);
                    }
                }
                UiAction::ClosePlaylistDetail => {
                    let dest = self.playlist_detail.return_to.unwrap_or(NavTab::Playlists);
                    self.playlist_detail = PlaylistDetailState::default();
                    self.active_tab = dest;
                }
                UiAction::LoadMorePlaylistDetail => {
                    if !self.demo_mode {
                        if let Some(id) = self.playlist_detail.browse_id.clone() {
                            self.spawn_load_playlist_detail(ctx, id, true);
                        }
                    }
                }
                UiAction::SubmitSearch => {
                    if !self.demo_mode {
                        let q = self.search_query.clone();
                        let f = self.search_filter;
                        self.spawn_search(ctx, q, f);
                    }
                }
                UiAction::SetSearchFilter(filter) => {
                    self.search_filter = filter;
                    if !self.demo_mode && !self.search_query.trim().is_empty() {
                        let q = self.search_query.clone();
                        self.spawn_search(ctx, q, filter);
                    }
                }
                UiAction::PlayTrack {
                    track,
                    queue,
                    index,
                } => {
                    self.pending_radio_for = None;
                    if self.demo_mode {
                        self.snapshot.current_track = Some(track.clone());
                        self.snapshot.queue = queue;
                        self.snapshot.queue_index = Some(index);
                        self.snapshot.duration_ms = track.duration_secs.unwrap_or(210) * 1000;
                        self.snapshot.position_ms = 0;
                        self.snapshot.status = PlaybackStatus::Playing;
                    } else {
                        self.engine.send(AudioCommand::PlayTrack {
                            track,
                            queue,
                            index,
                        });
                    }
                }
                UiAction::PlayTrackWithRadio(track) => {
                    self.pending_radio_for = Some(track.video_id.clone());
                    // Force track enrichment even if re-playing the currently loaded video_id
                    // so radio tracks from `/next` are always fetched and enqueued.
                    self.last_enriched_track_id = None;
                    if self.demo_mode {
                        self.snapshot.current_track = Some(track.clone());
                        self.snapshot.duration_ms = track.duration_secs.unwrap_or(210) * 1000;
                        self.snapshot.position_ms = 0;
                        self.snapshot.status = PlaybackStatus::Playing;
                    } else {
                        self.engine.send(AudioCommand::PlayTrack {
                            track: track.clone(),
                            queue: vec![track],
                            index: 0,
                        });
                        ctx.request_repaint();
                    }
                }
                UiAction::ShufflePlayTracks(tracks) => {
                    if tracks.is_empty() {
                        continue;
                    }
                    let seed = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.subsec_nanos() as usize)
                        .unwrap_or(0);
                    let start_idx = seed % tracks.len();
                    let first = tracks[start_idx].clone();
                    if self.demo_mode {
                        self.snapshot.shuffle = true;
                        self.snapshot.current_track = Some(first.clone());
                        self.snapshot.queue = tracks;
                        self.snapshot.queue_index = Some(start_idx);
                        self.snapshot.duration_ms = first.duration_secs.unwrap_or(210) * 1000;
                        self.snapshot.position_ms = 0;
                        self.snapshot.status = PlaybackStatus::Playing;
                    } else {
                        if !self.snapshot.shuffle {
                            self.engine.send(AudioCommand::ToggleShuffle);
                        }
                        self.engine.send(AudioCommand::PlayTrack {
                            track: first,
                            queue: tracks,
                            index: start_idx,
                        });
                    }
                }
                UiAction::PlayQueueIndex(idx) => {
                    if self.demo_mode {
                        if let Some(t) = self.snapshot.queue.get(idx).cloned() {
                            self.snapshot.current_track = Some(t.clone());
                            self.snapshot.queue_index = Some(idx);
                            self.snapshot.duration_ms = t.duration_secs.unwrap_or(210) * 1000;
                            self.snapshot.position_ms = 0;
                            self.snapshot.status = PlaybackStatus::Playing;
                        }
                    } else {
                        self.engine.send(AudioCommand::PlayQueueIndex(idx));
                    }
                }
                UiAction::PlayNext(track) => {
                    let title = track.title.clone();
                    if self.demo_mode {
                        let insert_at = self
                            .snapshot
                            .queue_index
                            .map(|i| (i + 1).min(self.snapshot.queue.len()))
                            .unwrap_or(0);
                        self.snapshot.queue.insert(insert_at, track);
                    } else {
                        self.engine.send(AudioCommand::PlayNext(track));
                    }
                    self.show_toast(format!("Playing \"{title}\" next"), false, false);
                }
                UiAction::Enqueue(track) => {
                    let title = track.title.clone();
                    if self.demo_mode {
                        self.snapshot.queue.push(track);
                    } else {
                        self.engine.send(AudioCommand::Enqueue(track));
                    }
                    self.show_toast(format!("Added \"{title}\" to Up Next"), false, false);
                }
                UiAction::TogglePlayPause => {
                    if self.demo_mode {
                        self.snapshot.status = match self.snapshot.status {
                            PlaybackStatus::Playing => PlaybackStatus::Paused,
                            _ => PlaybackStatus::Playing,
                        };
                    } else {
                        self.engine.send(AudioCommand::TogglePlayPause);
                    }
                }
                UiAction::NextTrack => {
                    if !self.demo_mode {
                        self.engine.send(AudioCommand::Next);
                    }
                }
                UiAction::PrevTrack => {
                    if !self.demo_mode {
                        self.engine.send(AudioCommand::Prev);
                    }
                }
                UiAction::SeekMs(ms) => {
                    self.snapshot.position_ms = ms;
                    self.snapshot_pos_updated_at = Instant::now();
                    if !self.demo_mode {
                        self.engine.send(AudioCommand::SeekMs(ms));
                    }
                }
                UiAction::SetVolume(vol) => {
                    let clamped = vol.clamp(0.0, 1.0);
                    self.snapshot.volume = clamped;
                    if clamped > 0.0 {
                        self.snapshot.muted = false;
                    }
                    if !self.demo_mode {
                        self.engine.send(AudioCommand::SetVolume(clamped));
                    }
                }
                UiAction::ToggleMute => {
                    self.snapshot.muted = !self.snapshot.muted;
                    if !self.demo_mode {
                        self.engine.send(AudioCommand::ToggleMute);
                    }
                }
                UiAction::ToggleShuffle => {
                    self.snapshot.shuffle = !self.snapshot.shuffle;
                    if !self.demo_mode {
                        self.engine.send(AudioCommand::ToggleShuffle);
                    }
                }
                UiAction::CycleRepeat => {
                    self.snapshot.repeat = self.snapshot.repeat.next();
                    if !self.demo_mode {
                        self.engine.send(AudioCommand::CycleRepeat);
                    }
                }
                UiAction::ClearQueue => {
                    if self.demo_mode {
                        self.snapshot.queue.clear();
                        self.snapshot.queue_index = None;
                    } else {
                        self.engine.send(AudioCommand::ClearQueue);
                    }
                }
                UiAction::RateTrack { video_id, target } => {
                    if self.account.is_none() {
                        self.show_toast(
                            "Sign in with Google to like or dislike songs",
                            false,
                            true,
                        );
                        continue;
                    }
                    let previous = self
                        .find_track_like_status(&video_id)
                        .unwrap_or(LikeStatus::Indifferent);
                    let next_status = if previous == target {
                        LikeStatus::Indifferent
                    } else {
                        target
                    };
                    self.apply_like_status_everywhere(&video_id, next_status);
                    if let Some(mut cur) = self.snapshot.current_track.clone() {
                        if cur.video_id == video_id {
                            cur.like_status = next_status;
                            if !self.demo_mode {
                                self.engine.send(AudioCommand::UpdateCurrentTrackMeta(cur));
                            }
                        }
                    }
                    if !self.demo_mode {
                        self.spawn_rate_track(ctx, video_id, next_status, previous);
                    }
                }
                UiAction::OpenAuthModal => {
                    self.auth_modal.open = true;
                    self.auth_modal.error = None;
                }
                UiAction::CloseAuthModal => {
                    if !self.auth_modal.submitting {
                        self.auth_modal.open = false;
                        self.auth_modal.error = None;
                    }
                }
                UiAction::SubmitSignIn(raw) => {
                    if raw.trim().is_empty() {
                        self.auth_modal.error = Some(
                            "Paste a Copy as cURL command or Cookie header from music.youtube.com."
                                .to_owned(),
                        );
                    } else if !self.demo_mode {
                        self.spawn_sign_in(ctx, raw);
                    }
                }
                UiAction::SignOut => {
                    if self.demo_mode {
                        self.account = None;
                    } else {
                        self.spawn_sign_out(ctx);
                    }
                }
                UiAction::ToggleKaraokePanel => {
                    if self.active_tab == NavTab::Karaoke {
                        self.active_tab = NavTab::Discover;
                    } else {
                        self.show_karaoke_panel = !self.show_karaoke_panel;
                        if self.show_karaoke_panel {
                            self.show_queue_drawer = false;
                            self.lyrics_state.force_resync = true;
                        }
                    }
                }
                UiAction::OpenFullKaraoke => {
                    self.show_karaoke_panel = false;
                    self.active_tab = NavTab::Karaoke;
                    self.lyrics_state.force_resync = true;
                }
                UiAction::ToggleQueueDrawer => {
                    self.show_queue_drawer = !self.show_queue_drawer;
                    if self.show_queue_drawer {
                        self.show_karaoke_panel = false;
                    }
                }
                UiAction::AdjustLyricsOffset(delta_ms) => {
                    self.lyrics_state.offset_ms =
                        (self.lyrics_state.offset_ms + delta_ms).clamp(-10_000, 10_000);
                }
                UiAction::ResetLyricsOffset => {
                    self.lyrics_state.offset_ms = 0;
                }
                UiAction::DismissToast => {
                    self.toast = None;
                }
            }
        }
    }

    fn find_track_like_status(&self, video_id: &str) -> Option<LikeStatus> {
        if let Some(t) = &self.snapshot.current_track {
            if t.video_id == video_id {
                return Some(t.like_status);
            }
        }
        if let Some(t) = self.snapshot.queue.iter().find(|t| t.video_id == video_id) {
            return Some(t.like_status);
        }
        if let Some(liked) = &self.liked_songs {
            if let Some(t) = liked.tracks.iter().find(|t| t.video_id == video_id) {
                return Some(t.like_status);
            }
        }
        if let Some(detail) = &self.playlist_detail.detail {
            if let Some(t) = detail.tracks.iter().find(|t| t.video_id == video_id) {
                return Some(t.like_status);
            }
        }
        for section in self
            .home_feed
            .sections
            .iter()
            .chain(self.explore_feed.sections.iter())
        {
            for item in &section.items {
                if let HomeItem::Track(t) = item {
                    if t.video_id == video_id {
                        return Some(t.like_status);
                    }
                }
            }
        }
        if let Some(sr) = &self.search_results {
            if let Some(HomeItem::Track(t)) = &sr.top_result {
                if t.video_id == video_id {
                    return Some(t.like_status);
                }
            }
            if let Some(t) = sr.tracks.iter().find(|t| t.video_id == video_id) {
                return Some(t.like_status);
            }
        }
        None
    }

    fn apply_like_status_everywhere(&mut self, video_id: &str, status: LikeStatus) {
        if let Some(t) = self.snapshot.current_track.as_mut() {
            if t.video_id == video_id {
                t.like_status = status;
            }
        }
        for t in &mut self.snapshot.queue {
            if t.video_id == video_id {
                t.like_status = status;
            }
        }
        if let Some(liked) = self.liked_songs.as_mut() {
            for t in &mut liked.tracks {
                if t.video_id == video_id {
                    t.like_status = status;
                }
            }
        }
        if let Some(detail) = self.playlist_detail.detail.as_mut() {
            for t in &mut detail.tracks {
                if t.video_id == video_id {
                    t.like_status = status;
                }
            }
        }
        for section in self
            .home_feed
            .sections
            .iter_mut()
            .chain(self.explore_feed.sections.iter_mut())
        {
            for item in &mut section.items {
                if let HomeItem::Track(t) = item {
                    if t.video_id == video_id {
                        t.like_status = status;
                    }
                }
            }
        }
        if let Some(sr) = self.search_results.as_mut() {
            if let Some(HomeItem::Track(t)) = sr.top_result.as_mut() {
                if t.video_id == video_id {
                    t.like_status = status;
                }
            }
            for t in &mut sr.tracks {
                if t.video_id == video_id {
                    t.like_status = status;
                }
            }
        }
    }

    // ========================================================================
    // Keyboard Shortcuts, Toast, Screenshot Hook, & Low-CPU Repaint Policy
    // ========================================================================

    fn handle_keyboard_shortcuts(&self, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
        // Ctrl+F focuses Search from anywhere (unless auth modal is open).
        if !self.auth_modal.open
            && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F))
        {
            actions.push(UiAction::Navigate(NavTab::Search));
            return;
        }

        if self.auth_modal.open {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                actions.push(UiAction::CloseAuthModal);
            }
            return;
        }

        if ctx.wants_keyboard_input() {
            return;
        }

        let pos = self.effective_position_ms();
        let dur = self.snapshot.duration_ms;
        let vol = self.snapshot.volume;

        ctx.input(|i| {
            if i.key_pressed(egui::Key::Space) {
                actions.push(UiAction::TogglePlayPause);
            }
            if i.key_pressed(egui::Key::ArrowLeft) {
                actions.push(UiAction::SeekMs(pos.saturating_sub(5_000)));
            }
            if i.key_pressed(egui::Key::ArrowRight) {
                let target = pos.saturating_add(5_000);
                let clamped = if dur > 0 { target.min(dur) } else { target };
                actions.push(UiAction::SeekMs(clamped));
            }
            if i.key_pressed(egui::Key::ArrowUp) {
                actions.push(UiAction::SetVolume((vol + 0.05).clamp(0.0, 1.0)));
            }
            if i.key_pressed(egui::Key::ArrowDown) {
                actions.push(UiAction::SetVolume((vol - 0.05).clamp(0.0, 1.0)));
            }
            if i.key_pressed(egui::Key::L) {
                actions.push(UiAction::ToggleKaraokePanel);
            }
            if i.key_pressed(egui::Key::Q) {
                actions.push(UiAction::ToggleQueueDrawer);
            }
        });
    }

    fn render_toast(&mut self, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
        let Some(toast) = &self.toast else {
            return;
        };
        if Instant::now() >= toast.expires_at {
            self.toast = None;
            return;
        }

        let border = if toast.is_error {
            theme::DANGER
        } else {
            theme::BORDER_STRONG
        };
        let msg = toast.message.clone();
        let suggest_sign_in = toast.suggest_sign_in;

        egui::Area::new(egui::Id::new("toast_overlay"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-20.0, -(theme::PLAYER_BAR_HEIGHT + 16.0)))
            .order(egui::Order::Foreground)
            .fade_in(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(theme::BG_ELEVATED)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(msg)
                                    .size(13.0)
                                    .color(theme::TEXT_PRIMARY),
                            );
                            if suggest_sign_in {
                                ui.add_space(6.0);
                                if theme::accent_pill_button(ui, "Sign in").clicked() {
                                    actions.push(UiAction::OpenAuthModal);
                                    actions.push(UiAction::DismissToast);
                                }
                            }
                        });
                    });
            });
    }

    fn process_screenshot_capture(&mut self, ctx: &egui::Context) {
        let Some(out_path) = self.screenshot.path.clone() else {
            return;
        };
        if self.screenshot.completed {
            return;
        }

        // Check for incoming Screenshot event first.
        let mut captured_image = None;
        ctx.input(|i| {
            for ev in &i.events {
                if let egui::Event::Screenshot { image, .. } = ev {
                    captured_image = Some(image.clone());
                }
            }
        });

        if let Some(img) = captured_image {
            if let Some(parent) = out_path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            let width = img.size[0] as u32;
            let height = img.size[1] as u32;
            match image::save_buffer_with_format(
                &out_path,
                img.as_raw(),
                width,
                height,
                image::ColorType::Rgba8,
                image::ImageFormat::Png,
            ) {
                Ok(()) => {
                    tracing::info!(
                        "saved screenshot ({width}x{height}) to {}",
                        out_path.display()
                    );
                }
                Err(err) => {
                    tracing::error!("failed writing screenshot {}: {err}", out_path.display());
                }
            }
            self.screenshot.completed = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        self.screenshot.frames_rendered += 1;
        if !self.screenshot.requested && self.screenshot.frames_rendered >= 4 {
            self.screenshot.requested = true;
            self.screenshot.requested_at = Some(Instant::now());
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                egui::UserData::default(),
            ));
        } else if let Some(req_at) = self.screenshot.requested_at {
            if req_at.elapsed() > Duration::from_secs(8) {
                tracing::error!("timed out waiting for egui::Event::Screenshot");
                self.screenshot.completed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Strict zero-waste repaint policy designed for CS2 / low-CPU gaming background playback.
    fn schedule_repaint(&self, ctx: &egui::Context) {
        if self.screenshot.is_active() {
            ctx.request_repaint();
            return;
        }

        // Minimized window -> ZERO scheduled repaints (0% GPU / 0% UI CPU while gaming!).
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if minimized {
            return;
        }

        let is_playing = matches!(self.snapshot.status, PlaybackStatus::Playing);
        let is_buffering = matches!(self.snapshot.status, PlaybackStatus::Buffering);
        let karaoke_visible = self.active_tab == NavTab::Karaoke || self.show_karaoke_panel;

        if is_playing && karaoke_visible && !self.demo_mode {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else if (is_playing && !self.demo_mode) || is_buffering || self.has_active_spinner() {
            ctx.request_repaint_after(Duration::from_millis(250));
        } else if let Some(toast) = &self.toast {
            let now = Instant::now();
            if toast.expires_at > now {
                ctx.request_repaint_after(toast.expires_at - now);
            }
        }
        // When Paused / Stopped and idle: NO scheduled repaint at all.
        // Background Tokio tasks and the audio wake bridge call `ctx.request_repaint()` on demand.
    }
}

impl eframe::App for YtMusicApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        self.window_minimized.store(minimized, Ordering::Relaxed);

        self.sync_audio_state(ctx);
        self.drain_async_results(ctx);
        self.art_cache.poll(ctx);

        let mut actions = Vec::new();
        self.handle_keyboard_shortcuts(ctx, &mut actions);

        // 1. Fixed bottom player bar
        views::player_bar::render(self, ctx, &mut actions);

        // 2. Slim left sidebar navigation rail
        views::sidebar::render(self, ctx, &mut actions);

        // 3. Optional right-hand drawer (Up Next Queue or Side Karaoke Panel)
        if self.show_queue_drawer {
            views::queue::render(self, ctx, &mut actions);
        } else if self.show_karaoke_panel && self.active_tab != NavTab::Karaoke {
            views::lyrics::render_side_panel(self, ctx, &mut actions);
        }

        // 4. Primary content canvas
        egui::CentralPanel::default()
            .frame(Frame::new().fill(theme::BG_CANVAS).inner_margin(Margin::ZERO))
            .show(ctx, |ui| match self.active_tab {
                NavTab::Discover => views::home::render(self, ui, &mut actions),
                NavTab::LikedSongs => views::liked::render(self, ui, &mut actions),
                NavTab::Playlists => views::playlists::render(self, ui, &mut actions),
                NavTab::Search => views::search::render(self, ui, &mut actions),
                NavTab::Karaoke => views::lyrics::render_full(self, ui, &mut actions),
            });

        // 5. Auth modal overlay (if open)
        if self.auth_modal.open {
            views::auth_modal::render(self, ctx, &mut actions);
        }

        // 6. Floating toast notification
        self.render_toast(ctx, &mut actions);

        // 7. Dispatch collected actions
        self.handle_actions(ctx, actions);

        // 8. Verifier `--screenshot` capture hook
        self.process_screenshot_capture(ctx);

        // 9. CS2-safe repaint scheduler
        self.schedule_repaint(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.engine.send(AudioCommand::Shutdown);
    }
}

/// Event-driven Tokio bridge that wakes the UI thread whenever `audio-engine`
/// publishes a state snapshot or discrete event — suppressed while minimized for 0% CS2 overhead.
fn spawn_audio_wake_bridge(
    rt_handle: &Handle,
    mut snapshot_rx: watch::Receiver<PlaybackSnapshot>,
    mut event_rx: broadcast::Receiver<AudioEvent>,
    ctx: egui::Context,
    window_minimized: Arc<AtomicBool>,
) {
    rt_handle.spawn(async move {
        loop {
            tokio::select! {
                res = snapshot_rx.changed() => {
                    if res.is_err() {
                        break;
                    }
                    if !window_minimized.load(Ordering::Relaxed) {
                        ctx.request_repaint();
                    }
                }
                res = event_rx.recv() => {
                    match res {
                        // Snapshots are already delivered via `snapshot_rx`; avoid duplicate wakes.
                        Ok(AudioEvent::Snapshot(_)) => {}
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                            if !window_minimized.load(Ordering::Relaxed) {
                                ctx.request_repaint();
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });
}

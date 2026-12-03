use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use audio_engine::AudioEngineHandle;
use egui::{Align2, CornerRadius, Frame, Margin, PointerButton, RichText, Stroke, Vec2};
use tokio::runtime::Handle;
use tokio::sync::{broadcast, mpsc, watch};
use ytm_api::YtmClient;
use ytm_core::{
    AccountInfo, ArtistDetail, AudioCommand, AudioEvent, HomeFeed, HomeItem, LikeStatus, Lyrics,
    NextQueue, PlaybackSnapshot, PlaybackStatus, PlaylistDetail, PlaylistSummary, SearchFilter,
    SearchResults, Track,
};

use crate::art_cache::ArtCache;
use crate::demo::{DemoCover, DemoView, build_demo_seed};
use crate::icons::{self, Icon};
use crate::install;
use crate::theme::{self, AlbumPalette, AppSettings, DynamicTheme, ThemeStyle};
use crate::updater::{self, InstallUpdateOutcome, ReleaseInfo, UpdateCheckResult, UpdateProgress};
use crate::views;

const MAX_NAV_HISTORY: usize = 50;
const MAX_ARTIST_CACHE: usize = 16;

/// CLI configuration options parsed in `main.rs`.
#[derive(Debug, Clone, Default)]
pub struct CliOptions {
    pub screenshot: Option<PathBuf>,
    pub demo_view: Option<DemoView>,
    pub demo_cover: Option<DemoCover>,
    pub demo_scrub_hover: bool,
}

/// Top-level workspace navigation destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Discover,
    LikedSongs,
    Playlists,
    Search,
    Karaoke,
    Artist,
}

/// Discover sub-mode switcher (`Home` vs `Explore`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoverMode {
    Home,
    Explore,
}

/// Concrete navigation snapshot stored in browser-style `Back` / `Forward` history stacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavDestination {
    Discover(DiscoverMode),
    LikedSongs,
    Playlists,
    PlaylistDetail {
        browse_id: String,
        summary: Option<PlaylistSummary>,
    },
    Search,
    Karaoke,
    Artist {
        name: String,
        browse_id: Option<String>,
    },
}

/// All user actions produced by view modules and dispatched centrally by `YtMusicApp`.
#[derive(Debug, Clone)]
pub enum UiAction {
    Navigate(NavTab),
    NavBack,
    NavForward,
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
    OpenArtist {
        name: String,
        browse_id: Option<String>,
    },
    RetryArtist,
    ToggleArtistBio,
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
    StartBrowserSignIn(usize),
    CancelBrowserSignIn,
    SubmitSignIn(String),
    SignOut,
    ToggleKaraokePanel,
    OpenFullKaraoke,
    ToggleQueueDrawer,
    AdjustLyricsOffset(i64),
    ResetLyricsOffset,
    SetThemeStyle(ThemeStyle),
    ToggleStylePicker,
    CloseStylePicker,
    CheckForUpdates,
    InstallAvailableUpdate,
    InstallDesktopApp,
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
    ArtistLoaded {
        request_id: u64,
        resolved_browse_id: Option<String>,
        result: Result<ArtistDetail, String>,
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
    UpdateChecked {
        manual: bool,
        result: Result<UpdateCheckResult, String>,
    },
    UpdateInstallFinished {
        release: ReleaseInfo,
        result: Result<InstallUpdateOutcome, String>,
    },
    DesktopAppInstalled(Result<String, String>),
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
    pub browser_signing_in: bool,
    pub active_browser_name: Option<String>,
    pub browser_cancel: Option<Arc<AtomicBool>>,
    pub detected_browsers: Vec<ytm_api::DetectedBrowser>,
    pub show_manual: bool,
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

/// State for the full Artist page.
#[derive(Default)]
pub struct ArtistPageState {
    pub request_id: u64,
    pub requested_name: String,
    pub browse_id: Option<String>,
    pub detail: Option<ArtistDetail>,
    pub loading: bool,
    pub error: Option<String>,
    pub bio_expanded: bool,
}

/// Ephemeral floating toast notification displayed above the bottom player bar.
pub struct Toast {
    pub message: String,
    pub is_error: bool,
    pub suggest_sign_in: bool,
    pub created_at: Instant,
    pub expires_at: Instant,
}

/// Interactive status for the in-app GitHub Releases updater.
#[derive(Debug, Clone, Default)]
pub enum UpdateUiStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Downloading {
        version: String,
        progress: f32,
        stage: String,
    },
    Applying,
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
    pub brand_icon_texture: Option<egui::TextureHandle>,
    pub dynamic_theme: DynamicTheme,
    pub theme_style: ThemeStyle,
    pub show_style_picker: bool,
    pub style_button_rect: Option<egui::Rect>,
    pub snapshot: PlaybackSnapshot,
    snapshot_pos_updated_at: Instant,
    window_minimized: Arc<AtomicBool>,
    pub demo_mode: bool,
    pub demo_scrub_hover: bool,

    // In-app updater & desktop integration state
    pub update_status: UpdateUiStatus,
    update_progress_rx: Option<mpsc::UnboundedReceiver<UpdateProgress>>,
    pub installed_as_app: bool,
    pub installing_app: bool,

    // Navigation & browser-style history
    pub active_tab: NavTab,
    pub discover_mode: DiscoverMode,
    pub show_karaoke_panel: bool,
    pub show_queue_drawer: bool,
    back_stack: Vec<NavDestination>,
    forward_stack: Vec<NavDestination>,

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

    // Artist page & lightweight in-memory LRU cache
    pub artist_page: ArtistPageState,
    artist_cache: HashMap<String, ArtistDetail>,
    demo_artists: HashMap<String, ArtistDetail>,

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

        spawn_audio_wake_bridge(
            &rt_handle,
            snapshot_rx.clone(),
            event_rx.resubscribe(),
            ctx.clone(),
            window_minimized.clone(),
        );

        let art_cache = ArtCache::new(rt_handle.clone());
        let demo_mode = cli.demo_view.is_some();
        let demo_scrub_hover = cli.demo_scrub_hover;
        let saved_settings = if demo_mode {
            AppSettings::default()
        } else {
            theme::load_settings()
        };
        let brand_icon_texture = theme::load_brand_icon_color_image().map(|img| {
            ctx.load_texture("resona_brand_icon", img, egui::TextureOptions::LINEAR)
        });

        // Prevent persisted user scroll/widget memory (app.ron) from leaking into demo or screenshot runs.
        if demo_mode || cli.screenshot.is_some() {
            ctx.memory_mut(|m| m.data.clear());
        }

        let installed_as_app = if demo_mode || cli.screenshot.is_some() {
            true
        } else {
            install::is_installed_as_app()
        };

        let mut app = Self {
            rt_handle,
            client,
            engine,
            snapshot_rx,
            event_rx,
            async_tx,
            async_rx,
            art_cache,
            brand_icon_texture,
            dynamic_theme: DynamicTheme::default(),
            theme_style: saved_settings.theme_style,
            show_style_picker: false,
            style_button_rect: None,
            snapshot: initial_snapshot,
            snapshot_pos_updated_at: Instant::now(),
            window_minimized,
            demo_mode,
            demo_scrub_hover,
            update_status: UpdateUiStatus::Idle,
            update_progress_rx: None,
            installed_as_app,
            installing_app: false,
            active_tab: NavTab::Discover,
            discover_mode: DiscoverMode::Home,
            show_karaoke_panel: false,
            show_queue_drawer: false,
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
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
            artist_page: ArtistPageState::default(),
            artist_cache: HashMap::new(),
            demo_artists: HashMap::new(),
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
            app.apply_demo_seed(ctx, demo_view, cli.demo_cover);
        } else {
            app.spawn_load_session(ctx);
            app.spawn_load_home(ctx, DiscoverMode::Home, false);
            if !app.screenshot.is_active() {
                app.spawn_check_updates(ctx, false);
            }
        }

        app
    }

    /// Returns the currently displayed dynamic album-art palette.
    #[inline]
    pub fn palette(&self) -> AlbumPalette {
        self.dynamic_theme.current
    }

    /// True if browser-style Back navigation is available.
    #[inline]
    pub fn can_go_back(&self) -> bool {
        !self.back_stack.is_empty()
    }

    /// True if browser-style Forward navigation is available.
    #[inline]
    pub fn can_go_forward(&self) -> bool {
        !self.forward_stack.is_empty()
    }

    fn apply_demo_seed(
        &mut self,
        ctx: &egui::Context,
        view: DemoView,
        cover_override: Option<DemoCover>,
    ) {
        let seed = build_demo_seed();
        self.account = Some(seed.account);
        self.home_feed = seed.home_feed;
        self.explore_feed = seed.explore_feed;
        self.liked_songs = Some(seed.liked_songs);
        self.playlists = seed.playlists;
        self.search_results = Some(seed.search_results);
        self.snapshot = seed.snapshot;
        self.demo_artists = seed.artists_by_id;

        // Give each demo screen a cohesive, vivid active album cover so dynamic color
        // adaptation shines across every view (overridable via `--demo-cover`).
        let mut set_active_demo_track = |idx: usize, pos_ms: u64| {
            if let Some(track) = self.snapshot.queue.get(idx).cloned() {
                self.snapshot.duration_ms = track.duration_secs.unwrap_or(210) * 1000;
                self.snapshot.position_ms = pos_ms;
                self.snapshot.current_track = Some(track);
                self.snapshot.queue_index = Some(idx);
            }
        };

        match view {
            DemoView::Home => {
                self.active_tab = NavTab::Discover;
                self.discover_mode = DiscoverMode::Home;
                set_active_demo_track(0, 62_000); // Cobalt / Indigo
            }
            DemoView::Liked => {
                self.active_tab = NavTab::LikedSongs;
                set_active_demo_track(4, 84_000); // Shibuya Rain -> Emerald Synth
            }
            DemoView::Playlists => {
                self.active_tab = NavTab::Playlists;
                set_active_demo_track(2, 108_000); // Solaris Drift -> Warm Amber Gold
            }
            DemoView::Search => {
                self.active_tab = NavTab::Search;
                self.search_query = "Nora Vance".to_owned();
                self.last_submitted_query = "Nora Vance".to_owned();
                set_active_demo_track(1, 54_000); // Neon Pulse -> Neon Magenta
            }
            DemoView::Karaoke => {
                self.active_tab = NavTab::Karaoke;
                // Mid-line inside active lyric line (46_500..51_800) for Midnight Horizon
                set_active_demo_track(0, 49_050);
            }
            DemoView::Artist => {
                self.active_tab = NavTab::Artist;
                let artist = seed.featured_artist.clone();
                if let Some(top_song) = artist.top_songs.first().cloned() {
                    self.snapshot.duration_ms = top_song.duration_secs.unwrap_or(240) * 1000;
                    self.snapshot.position_ms = 76_000;
                    self.snapshot.current_track = Some(top_song);
                }
                self.artist_page = ArtistPageState {
                    request_id: 1,
                    requested_name: artist.name.clone(),
                    browse_id: Some(artist.browse_id.clone()),
                    detail: Some(artist),
                    loading: false,
                    error: None,
                    bio_expanded: false,
                };
                self.back_stack
                    .push(NavDestination::Discover(DiscoverMode::Home));
            }
            DemoView::Auth => {
                self.active_tab = NavTab::Discover;
                self.account = None;
                self.auth_modal.open = true;
                self.auth_modal.detected_browsers = ytm_api::detect_installed_browsers();
                self.auth_modal.show_manual = self.auth_modal.detected_browsers.is_empty();
                self.snapshot.current_track = None;
                self.snapshot.status = PlaybackStatus::Stopped;
            }
            DemoView::Style => {
                self.active_tab = NavTab::Discover;
                self.discover_mode = DiscoverMode::Home;
                self.show_style_picker = true;
                set_active_demo_track(0, 62_000);
            }
        }

        if let Some(cover) = cover_override {
            let url = cover.demo_url().to_owned();
            let mut active_vid = None;
            if let Some(cur) = self.snapshot.current_track.as_mut() {
                cur.thumbnail_url = Some(url.clone());
                active_vid = Some(cur.video_id.clone());
            } else if let Some(first) = self.snapshot.queue.first().cloned() {
                let mut t = first;
                t.thumbnail_url = Some(url.clone());
                active_vid = Some(t.video_id.clone());
                self.snapshot.current_track = Some(t);
            }
            if let Some(idx) = self.snapshot.queue_index {
                if let Some(qt) = self.snapshot.queue.get_mut(idx) {
                    qt.thumbnail_url = Some(url.clone());
                }
            }
            if let Some(vid) = active_vid {
                for section in self
                    .home_feed
                    .sections
                    .iter_mut()
                    .chain(self.explore_feed.sections.iter_mut())
                {
                    for item in &mut section.items {
                        if let HomeItem::Track(t) = item {
                            if t.video_id == vid {
                                t.thumbnail_url = Some(url.clone());
                            }
                        }
                    }
                }
                if let Some(liked) = self.liked_songs.as_mut() {
                    for t in &mut liked.tracks {
                        if t.video_id == vid {
                            t.thumbnail_url = Some(url.clone());
                        }
                    }
                }
            }
        }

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

        // Snap dynamic palette immediately so frame 1 renders with the exact settled album palette.
        self.sync_dynamic_theme(ctx, false);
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
            || self.artist_page.loading
            || self.search_loading
            || self.lyrics_state.loading
            || self.auth_modal.submitting
            || self.auth_modal.browser_signing_in
            || self.art_cache.has_in_flight()
            || self.installing_app
            || matches!(
                self.update_status,
                UpdateUiStatus::Checking
                    | UpdateUiStatus::Downloading { .. }
                    | UpdateUiStatus::Applying
            )
    }

    fn show_toast(&mut self, message: impl Into<String>, is_error: bool, suggest_sign_in: bool) {
        let now = Instant::now();
        self.toast = Some(Toast {
            message: message.into(),
            is_error,
            suggest_sign_in,
            created_at: now,
            expires_at: now + Duration::from_secs(4),
        });
    }

    /// Determines the active artwork source (or locked user ThemeStyle preset) and updates/ticks `DynamicTheme`.
    fn sync_dynamic_theme(&mut self, ctx: &egui::Context, minimized: bool) {
        if let Some(preset) = self.theme_style.preset_palette() {
            let key = format!("preset:{:?}", self.theme_style);
            self.dynamic_theme
                .set_target(Some(&key), preset, self.demo_mode);
            self.dynamic_theme.tick(ctx, minimized);
            return;
        }

        let theme_art_url: Option<String> = self
            .snapshot
            .current_track
            .as_ref()
            .and_then(|t| t.thumbnail_url.clone())
            .or_else(|| match self.active_tab {
                NavTab::Artist => self.artist_page.detail.as_ref().and_then(|d| {
                    d.banner_url
                        .clone()
                        .or_else(|| d.thumbnail_url.clone())
                }),
                NavTab::Playlists if self.playlist_detail.browse_id.is_some() => self
                    .playlist_detail
                    .detail
                    .as_ref()
                    .and_then(|d| d.thumbnail_url.clone())
                    .or_else(|| {
                        self.playlist_detail
                            .summary_fallback
                            .as_ref()
                            .and_then(|s| s.thumbnail_url.clone())
                    }),
                NavTab::LikedSongs => self
                    .liked_songs
                    .as_ref()
                    .and_then(|l| l.thumbnail_url.clone()),
                _ => None,
            });

        match theme_art_url {
            Some(url) => {
                if let Some(pal) = self.art_cache.ensure_palette(ctx, &url) {
                    self.dynamic_theme
                        .set_target(Some(&url), pal, self.demo_mode);
                }
            }
            None => {
                self.dynamic_theme
                    .set_target(None, AlbumPalette::default_studio(), self.demo_mode);
            }
        }

        self.dynamic_theme.tick(ctx, minimized);
    }

    // ========================================================================
    // Browser-Style Navigation History Helpers
    // ========================================================================

    fn current_destination(&self) -> NavDestination {
        match self.active_tab {
            NavTab::Discover => NavDestination::Discover(self.discover_mode),
            NavTab::LikedSongs => NavDestination::LikedSongs,
            NavTab::Playlists => {
                if let Some(bid) = &self.playlist_detail.browse_id {
                    NavDestination::PlaylistDetail {
                        browse_id: bid.clone(),
                        summary: self.playlist_detail.summary_fallback.clone(),
                    }
                } else {
                    NavDestination::Playlists
                }
            }
            NavTab::Search => NavDestination::Search,
            NavTab::Karaoke => NavDestination::Karaoke,
            NavTab::Artist => NavDestination::Artist {
                name: self
                    .artist_page
                    .detail
                    .as_ref()
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| self.artist_page.requested_name.clone()),
                browse_id: self
                    .artist_page
                    .detail
                    .as_ref()
                    .map(|d| d.browse_id.clone())
                    .or_else(|| self.artist_page.browse_id.clone()),
            },
        }
    }

    fn navigate_to(&mut self, ctx: &egui::Context, dest: NavDestination, record_history: bool) {
        let current = self.current_destination();
        if current == dest {
            return;
        }
        if record_history {
            if self.back_stack.len() >= MAX_NAV_HISTORY {
                self.back_stack.remove(0);
            }
            self.back_stack.push(current);
            self.forward_stack.clear();
        }
        self.apply_destination(ctx, dest);
    }

    fn apply_destination(&mut self, ctx: &egui::Context, dest: NavDestination) {
        match dest {
            NavDestination::Discover(mode) => {
                self.active_tab = NavTab::Discover;
                self.discover_mode = mode;
                self.playlist_detail.browse_id = None;
                if !self.demo_mode {
                    match mode {
                        DiscoverMode::Home
                            if self.home_feed.sections.is_empty() && !self.home_loading =>
                        {
                            self.spawn_load_home(ctx, DiscoverMode::Home, false);
                        }
                        DiscoverMode::Explore
                            if self.explore_feed.sections.is_empty() && !self.explore_loading =>
                        {
                            self.spawn_load_home(ctx, DiscoverMode::Explore, false);
                        }
                        _ => {}
                    }
                }
            }
            NavDestination::LikedSongs => {
                self.active_tab = NavTab::LikedSongs;
                self.playlist_detail.browse_id = None;
                if !self.demo_mode
                    && self.account.is_some()
                    && self.liked_songs.is_none()
                    && !self.liked_loading
                {
                    self.spawn_load_liked(ctx, false);
                }
            }
            NavDestination::Playlists => {
                self.active_tab = NavTab::Playlists;
                self.playlist_detail.browse_id = None;
                if !self.demo_mode
                    && self.account.is_some()
                    && self.playlists.is_empty()
                    && !self.playlists_loading
                {
                    self.spawn_load_playlists(ctx);
                }
            }
            NavDestination::PlaylistDetail { browse_id, summary } => {
                self.active_tab = NavTab::Playlists;
                let same_loaded = self.playlist_detail.browse_id.as_deref()
                    == Some(browse_id.as_str())
                    && self.playlist_detail.detail.is_some();
                if !same_loaded {
                    let title = summary
                        .as_ref()
                        .map(|s| s.title.clone())
                        .unwrap_or_else(|| "Playlist".to_owned());
                    let subtitle = summary
                        .as_ref()
                        .map(|s| s.subtitle.clone())
                        .unwrap_or_default();
                    let thumb = summary.as_ref().and_then(|s| s.thumbnail_url.clone());

                    self.playlist_detail = PlaylistDetailState {
                        browse_id: Some(browse_id.clone()),
                        summary_fallback: summary,
                        detail: if self.demo_mode {
                            Some(PlaylistDetail {
                                browse_id: browse_id.clone(),
                                title,
                                subtitle,
                                description: Some(
                                    "Studio demo collection preview with full track controls."
                                        .to_owned(),
                                ),
                                thumbnail_url: thumb,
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
                        return_to: Some(NavTab::Playlists),
                    };
                    if !self.demo_mode {
                        self.spawn_load_playlist_detail(ctx, browse_id, false);
                    }
                }
            }
            NavDestination::Search => {
                self.active_tab = NavTab::Search;
                self.playlist_detail.browse_id = None;
                self.focus_search_input = true;
            }
            NavDestination::Karaoke => {
                self.active_tab = NavTab::Karaoke;
                self.show_karaoke_panel = false;
                self.playlist_detail.browse_id = None;
                self.lyrics_state.force_resync = true;
            }
            NavDestination::Artist { name, browse_id } => {
                self.active_tab = NavTab::Artist;
                self.playlist_detail.browse_id = None;
                self.open_artist_impl(ctx, name, browse_id);
            }
        }
    }

    fn open_artist_impl(&mut self, ctx: &egui::Context, name: String, browse_id: Option<String>) {
        // 1. Demo mode instant artist lookup (with synthesized fallback for any clicked artist)
        if self.demo_mode {
            let found = browse_id
                .as_deref()
                .and_then(|id| self.demo_artists.get(id).cloned())
                .or_else(|| {
                    let needle = name.to_ascii_lowercase();
                    self.demo_artists
                        .values()
                        .find(|a| a.name.to_ascii_lowercase() == needle)
                        .cloned()
                })
                .unwrap_or_else(|| self.synthesize_demo_artist(&name, browse_id.as_deref()));

            self.artist_page = ArtistPageState {
                request_id: self.artist_page.request_id.wrapping_add(1),
                requested_name: found.name.clone(),
                browse_id: Some(found.browse_id.clone()),
                detail: Some(found),
                loading: false,
                error: None,
                bio_expanded: false,
            };
            return;
        }

        // 2. Check in-memory LRU cache for instant Back/Forward & revisit feel
        let cached = browse_id
            .as_deref()
            .and_then(|id| self.artist_cache.get(id).cloned())
            .or_else(|| {
                let key = format!("name:{}", name.to_ascii_lowercase());
                self.artist_cache.get(&key).cloned()
            });

        if let Some(detail) = cached {
            self.artist_page = ArtistPageState {
                request_id: self.artist_page.request_id.wrapping_add(1),
                requested_name: detail.name.clone(),
                browse_id: Some(detail.browse_id.clone()),
                detail: Some(detail),
                loading: false,
                error: None,
                bio_expanded: false,
            };
            return;
        }

        // 3. Fetch asynchronously (smartly resolving browse_id when missing!)
        self.spawn_load_artist(ctx, name, browse_id);
    }

    fn synthesize_demo_artist(&self, name: &str, browse_id: Option<&str>) -> ArtistDetail {
        let fallback_tracks: Vec<Track> = self
            .liked_songs
            .as_ref()
            .map(|l| l.tracks.iter().take(5).cloned().collect())
            .unwrap_or_default();
        ArtistDetail {
            browse_id: browse_id.unwrap_or("UC_DEMO_ARTIST").to_owned(),
            name: name.to_owned(),
            description: Some(format!(
                "{name} — studio recording artist on Resona demo catalog."
            )),
            subscribers: Some("840K subscribers · 1.6M monthly listeners".to_owned()),
            thumbnail_url: Some(format!("demo://avatar_{name}")),
            banner_url: Some(format!("demo://banner_{name}")),
            top_songs: fallback_tracks,
            top_songs_browse_id: None,
            albums: self.playlists.iter().take(3).cloned().collect(),
            singles: self.playlists.iter().skip(3).take(2).cloned().collect(),
            related_artists: self
                .search_results
                .as_ref()
                .map(|s| s.artists.iter().take(4).cloned().collect())
                .unwrap_or_default(),
        }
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
                let needs_auth = msg.contains("authentication required")
                    || msg.contains("LOGIN_REQUIRED")
                    || msg.contains("sign in");
                let display = msg
                    .strip_prefix("authentication required: ")
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Playback error: {msg}"));
                self.show_toast(display, true, needs_auth);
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
        if let Some(rx) = &mut self.update_progress_rx {
            while let Ok(progress) = rx.try_recv() {
                match progress {
                    UpdateProgress::Downloading { downloaded, total } => {
                        let frac = match total {
                            Some(t) if t > 0 => (downloaded as f32 / t as f32).clamp(0.0, 1.0),
                            _ => 0.0,
                        };
                        let pct = (frac * 100.0).round() as u32;
                        let version = match &self.update_status {
                            UpdateUiStatus::Downloading { version, .. } => version.clone(),
                            UpdateUiStatus::Available(rel) => rel.version.clone(),
                            _ => String::new(),
                        };
                        self.update_status = UpdateUiStatus::Downloading {
                            version,
                            progress: frac,
                            stage: format!("{pct}%"),
                        };
                    }
                    UpdateProgress::Verifying => {
                        let version = match &self.update_status {
                            UpdateUiStatus::Downloading { version, .. } => version.clone(),
                            _ => String::new(),
                        };
                        self.update_status = UpdateUiStatus::Downloading {
                            version,
                            progress: 1.0,
                            stage: "Verifying…".to_owned(),
                        };
                    }
                    UpdateProgress::Installing | UpdateProgress::ReadyToRestart => {
                        self.update_status = UpdateUiStatus::Applying;
                    }
                }
            }
        }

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
                    let was_active =
                        self.auth_modal.submitting || self.auth_modal.browser_signing_in;
                    self.auth_modal.submitting = false;
                    self.auth_modal.browser_signing_in = false;
                    self.auth_modal.active_browser_name = None;
                    self.auth_modal.browser_cancel = None;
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
                            if was_active {
                                self.auth_modal.error = Some(err);
                            }
                        }
                    }
                }
                AsyncResult::SignedOut(res) => {
                    self.account = None;
                    self.liked_songs = None;
                    self.playlists.clear();
                    match res {
                        Ok(()) => {
                            self.show_toast("Signed out and cleared local session", false, false)
                        }
                        Err(err) => {
                            self.show_toast(format!("Sign out warning: {err}"), true, false)
                        }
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
                AsyncResult::ArtistLoaded {
                    request_id,
                    resolved_browse_id,
                    result,
                } => {
                    if self.artist_page.request_id != request_id {
                        continue;
                    }
                    self.artist_page.loading = false;
                    if let Some(bid) = resolved_browse_id {
                        self.artist_page.browse_id = Some(bid);
                    }
                    match result {
                        Ok(detail) => {
                            self.artist_page.error = None;
                            if self.artist_cache.len() >= MAX_ARTIST_CACHE * 2 {
                                self.artist_cache.clear();
                            }
                            if !detail.browse_id.is_empty() {
                                self.artist_cache
                                    .insert(detail.browse_id.clone(), detail.clone());
                            }
                            if !detail.name.is_empty() {
                                self.artist_cache.insert(
                                    format!("name:{}", detail.name.to_ascii_lowercase()),
                                    detail.clone(),
                                );
                            }
                            self.artist_page.detail = Some(detail);
                        }
                        Err(err) => {
                            self.artist_page.error = Some(err.clone());
                            self.show_toast(err, true, false);
                        }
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
                        if let Some(like_status) = next_q.like_status {
                            self.apply_like_status_everywhere(&video_id, like_status);
                            if let Some(mut cur) = self.snapshot.current_track.clone() {
                                if cur.video_id == video_id {
                                    cur.like_status = like_status;
                                    self.engine.send(AudioCommand::UpdateCurrentTrackMeta(cur));
                                }
                            }
                        }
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
                AsyncResult::UpdateChecked { manual, result } => match result {
                    Ok(UpdateCheckResult::UpdateAvailable(rel)) => {
                        let ver = rel.version.clone();
                        self.update_status = UpdateUiStatus::Available(rel);
                        if manual {
                            self.show_toast(
                                format!("Resona v{ver} is available — click Update in the sidebar"),
                                false,
                                false,
                            );
                        }
                    }
                    Ok(UpdateCheckResult::UpToDate { current }) => {
                        self.update_status = UpdateUiStatus::UpToDate;
                        if manual {
                            self.show_toast(
                                format!("Resona v{current} is up to date"),
                                false,
                                false,
                            );
                        }
                    }
                    Err(err) => {
                        self.update_status = UpdateUiStatus::Idle;
                        if manual {
                            self.show_toast(
                                format!("Update check failed: {err}"),
                                true,
                                false,
                            );
                        } else {
                            tracing::debug!(error = %err, "background update check skipped");
                        }
                    }
                },
                AsyncResult::UpdateInstallFinished { release, result } => {
                    self.update_progress_rx = None;
                    match result {
                        Ok(InstallUpdateOutcome::Relaunched) => {
                            self.update_status = UpdateUiStatus::Applying;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Ok(InstallUpdateOutcome::ExternalInstallRequired {
                            release_url,
                            reason,
                        }) => {
                            self.update_status = UpdateUiStatus::Available(release);
                            ctx.open_url(egui::OpenUrl::new_tab(release_url));
                            self.show_toast(reason, false, false);
                        }
                        Err(err) => {
                            self.update_status = UpdateUiStatus::Available(release);
                            self.show_toast(format!("Update failed: {err}"), true, false);
                        }
                    }
                }
                AsyncResult::DesktopAppInstalled(result) => {
                    self.installing_app = false;
                    match result {
                        Ok(msg) => {
                            self.installed_as_app = true;
                            self.show_toast(msg, false, false);
                        }
                        Err(err) => {
                            self.show_toast(format!("Install failed: {err}"), true, false);
                        }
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

    fn spawn_browser_sign_in(&mut self, ctx: &egui::Context, browser: ytm_api::DetectedBrowser) {
        if let Some(prev) = self.auth_modal.browser_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.auth_modal.browser_signing_in = true;
        self.auth_modal.active_browser_name = Some(browser.name.clone());
        self.auth_modal.browser_cancel = Some(cancel.clone());
        self.auth_modal.error = None;

        let client = self.client.clone();
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        self.rt_handle.spawn(async move {
            let res = client
                .sign_in_with_browser(&browser, cancel)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncResult::SignedIn(res));
            ctx.request_repaint();
        });
    }

    fn cancel_browser_sign_in(&mut self) {
        if let Some(cancel) = self.auth_modal.browser_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.auth_modal.browser_signing_in = false;
        self.auth_modal.active_browser_name = None;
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

    fn spawn_load_artist(&mut self, ctx: &egui::Context, name: String, browse_id: Option<String>) {
        self.artist_page.request_id = self.artist_page.request_id.wrapping_add(1);
        let request_id = self.artist_page.request_id;
        self.artist_page.requested_name = name.clone();
        self.artist_page.browse_id = browse_id.clone();
        self.artist_page.detail = None;
        self.artist_page.loading = true;
        self.artist_page.error = None;
        self.artist_page.bio_expanded = false;

        let client = self.client.clone();
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        self.rt_handle.spawn(async move {
            let resolved = match browse_id {
                Some(id) if !id.trim().is_empty() => Ok(id),
                _ => match client.resolve_artist_browse_id(&name).await {
                    Ok(Some(id)) => Ok(id),
                    Ok(None) => Err(format!("Could not find an artist page for \"{name}\".")),
                    Err(err) => Err(err.to_string()),
                },
            };

            let (resolved_browse_id, result) = match resolved {
                Ok(id) => {
                    let res = client.get_artist(&id).await.map_err(|e| e.to_string());
                    (Some(id), res)
                }
                Err(err) => (None, Err(err)),
            };

            let _ = tx.send(AsyncResult::ArtistLoaded {
                request_id,
                resolved_browse_id,
                result,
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

    fn spawn_check_updates(&mut self, ctx: &egui::Context, manual: bool) {
        if matches!(
            self.update_status,
            UpdateUiStatus::Checking
                | UpdateUiStatus::Downloading { .. }
                | UpdateUiStatus::Applying
        ) {
            return;
        }
        if manual {
            self.update_status = UpdateUiStatus::Checking;
        }
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        self.rt_handle.spawn(async move {
            let res = updater::check_latest_release().await;
            let _ = tx.send(AsyncResult::UpdateChecked {
                manual,
                result: res,
            });
            ctx.request_repaint();
        });
    }

    fn spawn_install_update(&mut self, ctx: &egui::Context, release: ReleaseInfo) {
        let (prog_tx, prog_rx) = mpsc::unbounded_channel();
        self.update_progress_rx = Some(prog_rx);
        self.update_status = UpdateUiStatus::Downloading {
            version: release.version.clone(),
            progress: 0.0,
            stage: "0%".to_owned(),
        };

        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        self.rt_handle.spawn(async move {
            // Relay progress updates while waking the UI cleanly on each chunk.
            let (inner_tx, mut inner_rx) = mpsc::unbounded_channel();
            let ctx_prog = ctx.clone();
            let relay = tokio::spawn(async move {
                while let Some(p) = inner_rx.recv().await {
                    let _ = prog_tx.send(p);
                    ctx_prog.request_repaint();
                }
            });

            let res = updater::download_and_install_update(&release, Some(inner_tx)).await;
            let _ = relay.await;
            let _ = tx.send(AsyncResult::UpdateInstallFinished {
                release,
                result: res,
            });
            ctx.request_repaint();
        });
    }

    fn spawn_install_desktop_app(&mut self, ctx: &egui::Context) {
        if self.installing_app {
            return;
        }
        self.installing_app = true;
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = install::install_app();
            let _ = tx.send(AsyncResult::DesktopAppInstalled(res));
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
                    let dest = match tab {
                        NavTab::Discover => NavDestination::Discover(self.discover_mode),
                        NavTab::LikedSongs => NavDestination::LikedSongs,
                        NavTab::Playlists => NavDestination::Playlists,
                        NavTab::Search => NavDestination::Search,
                        NavTab::Karaoke => NavDestination::Karaoke,
                        NavTab::Artist => NavDestination::Artist {
                            name: self.artist_page.requested_name.clone(),
                            browse_id: self.artist_page.browse_id.clone(),
                        },
                    };
                    self.navigate_to(ctx, dest, true);
                }
                UiAction::NavBack => {
                    if let Some(prev) = self.back_stack.pop() {
                        let current = self.current_destination();
                        self.forward_stack.push(current);
                        self.apply_destination(ctx, prev);
                    }
                }
                UiAction::NavForward => {
                    if let Some(next) = self.forward_stack.pop() {
                        let current = self.current_destination();
                        self.back_stack.push(current);
                        self.apply_destination(ctx, next);
                    }
                }
                UiAction::SwitchDiscover(mode) => {
                    self.navigate_to(ctx, NavDestination::Discover(mode), true);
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
                    self.navigate_to(
                        ctx,
                        NavDestination::PlaylistDetail {
                            browse_id,
                            summary: Some(summary),
                        },
                        true,
                    );
                    self.playlist_detail.return_to = Some(return_to);
                }
                UiAction::ClosePlaylistDetail => {
                    if self.can_go_back() {
                        if let Some(prev) = self.back_stack.pop() {
                            let current = self.current_destination();
                            self.forward_stack.push(current);
                            self.apply_destination(ctx, prev);
                        }
                    } else {
                        let dest = self.playlist_detail.return_to.unwrap_or(NavTab::Playlists);
                        self.playlist_detail = PlaylistDetailState::default();
                        self.active_tab = dest;
                    }
                }
                UiAction::LoadMorePlaylistDetail => {
                    if !self.demo_mode {
                        if let Some(id) = self.playlist_detail.browse_id.clone() {
                            self.spawn_load_playlist_detail(ctx, id, true);
                        }
                    }
                }
                UiAction::OpenArtist { name, browse_id } => {
                    let trimmed = name.trim().to_owned();
                    if trimmed.is_empty() && browse_id.is_none() {
                        continue;
                    }
                    self.navigate_to(
                        ctx,
                        NavDestination::Artist {
                            name: trimmed,
                            browse_id,
                        },
                        true,
                    );
                }
                UiAction::RetryArtist => {
                    let name = self.artist_page.requested_name.clone();
                    let bid = self.artist_page.browse_id.clone();
                    if !self.demo_mode {
                        self.spawn_load_artist(ctx, name, bid);
                    }
                }
                UiAction::ToggleArtistBio => {
                    self.artist_page.bio_expanded = !self.artist_page.bio_expanded;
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
                    self.auth_modal.detected_browsers = ytm_api::detect_installed_browsers();
                    if self.auth_modal.detected_browsers.is_empty() {
                        self.auth_modal.show_manual = true;
                    }
                }
                UiAction::CloseAuthModal => {
                    if self.auth_modal.browser_signing_in {
                        self.cancel_browser_sign_in();
                    }
                    if !self.auth_modal.submitting {
                        self.auth_modal.open = false;
                        self.auth_modal.error = None;
                    }
                }
                UiAction::StartBrowserSignIn(idx) => {
                    if let Some(browser) = self.auth_modal.detected_browsers.get(idx).cloned() {
                        if self.demo_mode {
                            self.auth_modal.browser_signing_in = true;
                            self.auth_modal.active_browser_name = Some(browser.name);
                        } else {
                            self.spawn_browser_sign_in(ctx, browser);
                        }
                    }
                }
                UiAction::CancelBrowserSignIn => {
                    self.cancel_browser_sign_in();
                    self.auth_modal.error = None;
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
                        self.navigate_to(ctx, NavDestination::Discover(self.discover_mode), true);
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
                    self.navigate_to(ctx, NavDestination::Karaoke, true);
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
                UiAction::SetThemeStyle(style) => {
                    self.theme_style = style;
                    if !self.demo_mode {
                        theme::save_settings(&AppSettings { theme_style: style });
                    }
                }
                UiAction::ToggleStylePicker => {
                    self.show_style_picker = !self.show_style_picker;
                }
                UiAction::CloseStylePicker => {
                    self.show_style_picker = false;
                }
                UiAction::CheckForUpdates => {
                    if !self.demo_mode {
                        self.spawn_check_updates(ctx, true);
                    } else {
                        self.show_toast(
                            format!("Resona v{} is up to date", updater::CURRENT_VERSION),
                            false,
                            false,
                        );
                    }
                }
                UiAction::InstallAvailableUpdate => {
                    if let UpdateUiStatus::Available(release) = self.update_status.clone() {
                        self.spawn_install_update(ctx, release);
                    }
                }
                UiAction::InstallDesktopApp => {
                    if !self.demo_mode {
                        self.spawn_install_desktop_app(ctx);
                    }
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
        if let Some(artist) = &self.artist_page.detail {
            if let Some(t) = artist.top_songs.iter().find(|t| t.video_id == video_id) {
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
        if let Some(artist) = self.artist_page.detail.as_mut() {
            for t in &mut artist.top_songs {
                if t.video_id == video_id {
                    t.like_status = status;
                }
            }
        }
        for artist in self.artist_cache.values_mut() {
            for t in &mut artist.top_songs {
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
        // Mouse Back / Forward side buttons work anywhere outside modal
        if !self.auth_modal.open {
            ctx.input(|i| {
                if i.pointer.button_clicked(PointerButton::Extra1) && self.can_go_back() {
                    actions.push(UiAction::NavBack);
                }
                if i.pointer.button_clicked(PointerButton::Extra2) && self.can_go_forward() {
                    actions.push(UiAction::NavForward);
                }
            });
        }

        // Ctrl+F focuses Search from anywhere (unless auth modal is open).
        if !self.auth_modal.open
            && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F))
        {
            actions.push(UiAction::Navigate(NavTab::Search));
            return;
        }

        // Alt+Left / Alt+Right browser-style navigation history
        if !self.auth_modal.open {
            let mut nav_consumed = false;
            ctx.input(|i| {
                if i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft) {
                    actions.push(UiAction::NavBack);
                    nav_consumed = true;
                } else if i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight) {
                    actions.push(UiAction::NavForward);
                    nav_consumed = true;
                }
            });
            if nav_consumed {
                return;
            }
        }

        if self.auth_modal.open {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                actions.push(UiAction::CloseAuthModal);
            }
            return;
        }

        if self.show_style_picker && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            actions.push(UiAction::CloseStylePicker);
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
            if !i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft) {
                actions.push(UiAction::SeekMs(pos.saturating_sub(5_000)));
            }
            if !i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight) {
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
        let now = Instant::now();
        if now >= toast.expires_at {
            self.toast = None;
            return;
        }

        let palette = self.palette();
        let border = if toast.is_error {
            theme::DANGER
        } else {
            palette.primary
        };
        let msg = toast.message.clone();
        let suggest_sign_in = toast.suggest_sign_in;
        let enter_t = (toast.created_at.elapsed().as_secs_f32() / 0.16).clamp(0.0, 1.0);
        let slide_y = (1.0 - enter_t) * 14.0;

        let max_toast_width = (ctx.content_rect().width() - 48.0).clamp(240.0, 560.0);

        egui::Area::new(egui::Id::new("toast_overlay"))
            .anchor(
                Align2::RIGHT_BOTTOM,
                Vec2::new(-20.0, -(theme::PLAYER_BAR_HEIGHT + 16.0) + slide_y),
            )
            .order(egui::Order::Foreground)
            .fade_in(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(palette.bg_hover)
                    .stroke(Stroke::new(1.2_f32, border))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_max_width(max_toast_width);
                        ui.horizontal(|ui| {
                            let reserve = if suggest_sign_in { 112.0 } else { 32.0 };
                            let text_max = (max_toast_width - reserve).max(160.0);
                            ui.vertical(|ui| {
                                ui.set_max_width(text_max);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(msg)
                                            .size(13.0)
                                            .color(theme::TEXT_PRIMARY),
                                    )
                                    .wrap(),
                                );
                            });
                            if suggest_sign_in {
                                ui.add_space(6.0);
                                if theme::accent_pill_button(ui, &palette, "Sign in").clicked() {
                                    actions.push(UiAction::OpenAuthModal);
                                    actions.push(UiAction::DismissToast);
                                }
                            }
                            if icons::icon_button(
                                ui,
                                Icon::Close,
                                22.0,
                                10.5,
                                theme::TEXT_MUTED,
                                theme::TEXT_PRIMARY,
                                None,
                                "Dismiss",
                            )
                            .clicked()
                            {
                                actions.push(UiAction::DismissToast);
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

        // Minimized window -> ZERO scheduled repaints (0.00% GPU / 0.00% UI CPU while gaming!).
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if minimized {
            return;
        }

        // Smooth 400ms album-art palette crossfade ONLY while transitioning (0 extra repaints once settled).
        if self.dynamic_theme.is_transitioning() {
            ctx.request_repaint_after(Duration::from_millis(16));
            return;
        }

        let is_playing = matches!(self.snapshot.status, PlaybackStatus::Playing);
        let is_buffering = matches!(self.snapshot.status, PlaybackStatus::Buffering);
        let karaoke_visible = self.active_tab == NavTab::Karaoke || self.show_karaoke_panel;
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));

        if is_playing && karaoke_visible && !self.demo_mode {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else if is_playing && focused && !self.demo_mode {
            // Smooth ~15 FPS equalizer bars & playback clock when actively viewing the app.
            ctx.request_repaint_after(Duration::from_millis(66));
        } else if (is_playing && !self.demo_mode) || is_buffering || self.has_active_spinner() {
            // Unfocused (e.g. visible on 2nd monitor during CS2) or loading -> light 4 FPS cap.
            ctx.request_repaint_after(Duration::from_millis(250));
        } else if let Some(toast) = &self.toast {
            let now = Instant::now();
            if toast.created_at.elapsed() < Duration::from_millis(180) {
                ctx.request_repaint_after(Duration::from_millis(16));
            } else if toast.expires_at > now {
                ctx.request_repaint_after(toast.expires_at - now);
            }
        }
        // When Paused / Stopped & theme settled: NO scheduled repaint at all (0.00% idle CPU!).
    }
}

impl eframe::App for YtMusicApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        self.window_minimized.store(minimized, Ordering::Relaxed);

        self.sync_audio_state(ctx);
        self.drain_async_results(ctx);
        self.art_cache.poll(ctx);
        self.sync_dynamic_theme(ctx, minimized);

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

        // 4. Primary content canvas with album-art-matched ambient wash
        let palette = self.palette();
        egui::CentralPanel::default()
            .frame(Frame::new().fill(palette.bg_canvas).inner_margin(Margin::ZERO))
            .show(ctx, |ui| {
                theme::paint_canvas_ambient_wash(ui.painter(), ui.max_rect(), &palette);
                match self.active_tab {
                    NavTab::Discover => views::home::render(self, ui, &mut actions),
                    NavTab::LikedSongs => views::liked::render(self, ui, &mut actions),
                    NavTab::Playlists => views::playlists::render(self, ui, &mut actions),
                    NavTab::Search => views::search::render(self, ui, &mut actions),
                    NavTab::Karaoke => views::lyrics::render_full(self, ui, &mut actions),
                    NavTab::Artist => views::artist::render(self, ui, &mut actions),
                }
            });

        // 5. Floating Theme Style picker popover (if open)
        if self.show_style_picker {
            views::sidebar::render_style_picker_popover(self, ctx, &mut actions);
        }

        // 6. Auth modal overlay (if open)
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

    fn persist_egui_memory(&self) -> bool {
        !self.demo_mode && self.screenshot.path.is_none()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.cancel_browser_sign_in();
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

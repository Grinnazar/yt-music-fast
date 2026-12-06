use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use audio_engine::AudioEngineHandle;
use egui::{Align2, CornerRadius, Frame, Margin, PointerButton, RichText, Stroke, Vec2};
use raw_window_handle::RawWindowHandle;
use tokio::runtime::Handle;
use tokio::sync::{broadcast, mpsc, watch};
use ytm_api::YtmClient;
use ytm_core::{
    AccountInfo, ArtistDetail, AudioCommand, AudioEvent, AudioQuality, HomeFeed, HomeItem,
    LikeStatus, Lyrics, NextQueue, PlaybackSnapshot, PlaybackStatus, PlaylistDetail,
    PlaylistSummary, RepeatMode, SearchFilter, SearchResults, Track,
};

use crate::anim::{self, SmoothProgress};
use crate::art_cache::ArtCache;
use crate::demo::{DemoCover, DemoView, build_demo_seed};
use crate::icons::{self, Icon};
use crate::install::{self, DesktopIntegrationStatus};
use crate::single_instance::SingleInstanceGuard;
use crate::theme::{self, AlbumPalette, AppSettings, DynamicTheme, ThemeStyle};
use crate::tray::{self, CloseDecision, TrayController, WindowWakeTarget};
use crate::updater::{self, InstallUpdateOutcome, ReleaseInfo, UpdateCheckResult, UpdateProgress};
use crate::views;

const MAX_NAV_HISTORY: usize = 50;
const MAX_ARTIST_CACHE: usize = 16;
const VOLUME_SAVE_DEBOUNCE: Duration = Duration::from_millis(400);
const MAX_AUTOPLAY_RADIO_TRACKS: usize = 20;

/// CLI configuration options parsed in `main.rs`.
#[derive(Debug, Clone, Default)]
pub struct CliOptions {
    pub screenshot: Option<PathBuf>,
    pub demo_view: Option<DemoView>,
    pub demo_cover: Option<DemoCover>,
    pub demo_scrub_hover: bool,
    pub demo_scale: Option<f32>,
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
    Settings,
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
    Settings,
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
    SetUiScale(f32),
    ToggleStylePicker,
    CloseStylePicker,
    SetCloseToTray(bool),
    SetAnimationsEnabled(bool),
    SetAutoCheckUpdates(bool),
    SetLaunchAtLogin(bool),
    SetAutoplayRadio(bool),
    SetRememberVolume(bool),
    SetAudioQuality(AudioQuality),
    ClearArtworkCache,
    OpenConfigFolder,
    CheckForUpdates,
    InstallAvailableUpdate,
    InstallDesktopApp,
    UninstallDesktopApp,
    DismissToast,
    QuitApp,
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
        already_enqueued_radio: bool,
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
    DesktopAppUninstalled(Result<String, String>),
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
    pub settings: AppSettings,
    pub theme_style: ThemeStyle,
    pub show_style_picker: bool,
    pub style_button_rect: Option<egui::Rect>,
    pub snapshot: PlaybackSnapshot,
    smooth_progress: SmoothProgress,
    cached_position_ms: f64,
    view_transition_started: Option<Instant>,
    window_minimized: Arc<AtomicBool>,
    window_hidden: Arc<AtomicBool>,
    explicit_quit: Arc<AtomicBool>,
    tray: TrayController,
    single_instance: SingleInstanceGuard,
    pub demo_mode: bool,
    pub demo_scrub_hover: bool,

    // In-app updater & desktop integration state
    pub update_status: UpdateUiStatus,
    update_progress_rx: Option<mpsc::UnboundedReceiver<UpdateProgress>>,
    pub installed_as_app: bool,
    pub desktop_integration: DesktopIntegrationStatus,
    pub installing_app: bool,
    volume_save_due: Option<Instant>,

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
    last_autoplayed_track_id: Option<String>,

    // Player bar scrub drag state
    pub scrub_dragging_ms: Option<u64>,

    // Toast notification
    pub toast: Option<Toast>,

    // Screenshot CLI capture state
    screenshot: ScreenshotState,
}

impl YtMusicApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ctx: &egui::Context,
        rt_handle: Handle,
        client: Arc<YtmClient>,
        engine: AudioEngineHandle,
        snapshot_rx: watch::Receiver<PlaybackSnapshot>,
        event_rx: broadcast::Receiver<AudioEvent>,
        window_handle: Option<RawWindowHandle>,
        single_instance: SingleInstanceGuard,
        cli: CliOptions,
    ) -> Self {
        let (async_tx, async_rx) = mpsc::unbounded_channel();
        let mut initial_snapshot = snapshot_rx.borrow().clone();
        let window_minimized = Arc::new(AtomicBool::new(false));
        let window_hidden = Arc::new(AtomicBool::new(false));
        let explicit_quit = Arc::new(AtomicBool::new(false));

        let tray_enabled = cli.screenshot.is_none();
        let wake_target = WindowWakeTarget::from_raw_handle(ctx.clone(), window_handle);
        let tray = TrayController::spawn(
            &rt_handle,
            wake_target,
            engine.clone(),
            &initial_snapshot,
            window_hidden.clone(),
            window_minimized.clone(),
            explicit_quit.clone(),
            tray_enabled,
        );
        // Attach the live tray/window wake target so secondary launches restore & focus
        // immediately (and replay any activation signal that arrived during startup).
        single_instance.attach_tray(tray.clone());

        spawn_audio_wake_bridge(
            &rt_handle,
            snapshot_rx.clone(),
            event_rx.resubscribe(),
            ctx.clone(),
            window_minimized.clone(),
            window_hidden.clone(),
            tray.clone(),
        );

        let art_cache = ArtCache::new(rt_handle.clone());
        let demo_mode = cli.demo_view.is_some();
        let demo_scrub_hover = cli.demo_scrub_hover;
        let mut saved_settings = if demo_mode {
            AppSettings::default()
        } else {
            theme::load_settings()
        };
        saved_settings.ui_scale = saved_settings.sanitized_ui_scale();
        if let Some(scale) = cli.demo_scale {
            saved_settings.ui_scale = theme::clamp_ui_scale(scale);
        }

        // Apply saved UI zoom cleanly on startup (multiplies OS native DPI without fighting HiDPI).
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        ctx.set_zoom_factor(saved_settings.ui_scale);

        // Apply saved audio quality preference immediately to the stream resolver client.
        client.set_audio_quality(saved_settings.audio_quality);

        // Restore saved volume & mute state when enabled (never mutates engine in demo mode).
        if !demo_mode && saved_settings.remember_volume {
            let restored_vol = saved_settings.sanitized_volume();
            engine.send(AudioCommand::SetVolume(restored_vol));
            if saved_settings.saved_muted {
                engine.send(AudioCommand::ToggleMute);
            }
            initial_snapshot.volume = restored_vol;
            initial_snapshot.muted = saved_settings.saved_muted;
        }

        let brand_icon_texture = theme::load_brand_icon_color_image().map(|img| {
            ctx.load_texture("resona_brand_icon", img, egui::TextureOptions::LINEAR)
        });

        // Prevent persisted user scroll/widget memory (app.ron) from leaking into demo or screenshot runs.
        if demo_mode || cli.screenshot.is_some() {
            ctx.memory_mut(|m| m.data.clear());
        }

        let desktop_integration = if demo_mode || cli.screenshot.is_some() {
            DesktopIntegrationStatus::InstalledUser
        } else {
            install::desktop_integration_status()
        };
        let installed_as_app =
            !matches!(desktop_integration, DesktopIntegrationStatus::Portable);

        let initial_theme_style = saved_settings.theme_style;

        let initial_pos_ms = initial_snapshot.position_ms;
        let mut smooth_progress = SmoothProgress::default();
        smooth_progress.on_snapshot(
            initial_snapshot.current_track.as_ref().map(|t| t.video_id.as_str()),
            initial_pos_ms,
            matches!(initial_snapshot.status, PlaybackStatus::Playing),
            true,
            Instant::now(),
        );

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
            settings: saved_settings,
            theme_style: initial_theme_style,
            show_style_picker: false,
            style_button_rect: None,
            snapshot: initial_snapshot,
            smooth_progress,
            cached_position_ms: initial_pos_ms as f64,
            view_transition_started: None,
            window_minimized,
            window_hidden,
            explicit_quit,
            tray,
            single_instance,
            demo_mode,
            demo_scrub_hover,
            update_status: UpdateUiStatus::Idle,
            update_progress_rx: None,
            installed_as_app,
            desktop_integration,
            installing_app: false,
            volume_save_due: None,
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
            last_autoplayed_track_id: None,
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
                app.spawn_warmup_playback();
                if app.settings.auto_check_updates {
                    app.spawn_check_updates(ctx, false);
                }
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
            DemoView::Settings => {
                self.active_tab = NavTab::Settings;
                set_active_demo_track(0, 62_000);
                // Seed representative artwork entries so cache stats show realistic metrics.
                let seed_urls: Vec<String> = self
                    .snapshot
                    .queue
                    .iter()
                    .take(6)
                    .filter_map(|t| t.thumbnail_url.clone())
                    .chain(
                        self.account
                            .as_ref()
                            .and_then(|a| a.avatar_url.clone()),
                    )
                    .collect();
                for url in seed_urls {
                    let _ = self.art_cache.get(ctx, &url);
                }
                self.back_stack
                    .push(NavDestination::Discover(DiscoverMode::Home));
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

        // Snap dynamic palette & playback progress immediately so frame 1 renders settled.
        self.smooth_progress.on_snapshot(
            self.snapshot
                .current_track
                .as_ref()
                .map(|t| t.video_id.as_str()),
            self.snapshot.position_ms,
            matches!(self.snapshot.status, PlaybackStatus::Playing),
            true,
            Instant::now(),
        );
        self.cached_position_ms = self.snapshot.position_ms as f64;
        self.view_transition_started = None;
        self.sync_dynamic_theme(ctx, false);
    }

    /// Returns smooth sub-millisecond playback position for fluid scrub bar rendering.
    pub fn effective_position_ms_f64(&self) -> f64 {
        if let Some(drag_ms) = self.scrub_dragging_ms {
            return drag_ms as f64;
        }
        if self.demo_mode {
            return self.snapshot.position_ms as f64;
        }
        self.cached_position_ms
    }

    /// Returns interpolated live playback position in milliseconds for clock & karaoke sweeps.
    pub fn effective_position_ms(&self) -> u64 {
        self.effective_position_ms_f64().round().max(0.0) as u64
    }

    /// Starts the subtle ~130ms view content transition when animations are enabled.
    fn begin_view_transition(&mut self) {
        if self.settings.animations_enabled && !self.screenshot.is_active() {
            self.view_transition_started = Some(Instant::now());
        } else {
            self.view_transition_started = None;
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
        let instant =
            self.demo_mode || !self.settings.animations_enabled || self.screenshot.is_active();
        if let Some(preset) = self.theme_style.preset_palette() {
            let key = format!("preset:{:?}", self.theme_style);
            self.dynamic_theme.set_target(Some(&key), preset, instant);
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
                    self.dynamic_theme.set_target(Some(&url), pal, instant);
                }
            }
            None => {
                self.dynamic_theme
                    .set_target(None, AlbumPalette::default_studio(), instant);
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
            NavTab::Settings => NavDestination::Settings,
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
        self.begin_view_transition();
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
            NavDestination::Settings => {
                self.active_tab = NavTab::Settings;
                self.playlist_detail.browse_id = None;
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
            let status_changed = next.status != self.snapshot.status;
            let track_changed = next.current_track.as_ref().map(|t| t.video_id.as_str())
                != self
                    .snapshot
                    .current_track
                    .as_ref()
                    .map(|t| t.video_id.as_str());
            if next.position_ms != self.snapshot.position_ms || status_changed || track_changed {
                self.smooth_progress.on_snapshot(
                    next.current_track.as_ref().map(|t| t.video_id.as_str()),
                    next.position_ms,
                    matches!(next.status, PlaybackStatus::Playing),
                    status_changed || track_changed,
                    Instant::now(),
                );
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
                    let enqueue_radio = should_enqueue_radio_tracks(
                        self.settings.autoplay_radio,
                        self.pending_radio_for.as_deref(),
                        self.last_autoplayed_track_id.as_deref(),
                        &track.video_id,
                        &self.snapshot,
                    );
                    if self.pending_radio_for.as_deref() == Some(track.video_id.as_str()) {
                        self.pending_radio_for = None;
                    }
                    if enqueue_radio {
                        self.last_autoplayed_track_id = Some(track.video_id.clone());
                    }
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
                    let existing_queue = self.snapshot.queue.clone();
                    self.spawn_track_enrichment(ctx, track, enqueue_radio, existing_queue);
                }
            }
        } else {
            self.tray.sync_from_snapshot(&self.snapshot);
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
                AsyncResult::NextQueueLoaded {
                    video_id,
                    already_enqueued_radio,
                    result,
                } => {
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
                        }
                        if !already_enqueued_radio {
                            let should_enqueue = should_enqueue_radio_tracks(
                                self.settings.autoplay_radio,
                                self.pending_radio_for.as_deref(),
                                self.last_autoplayed_track_id.as_deref(),
                                &video_id,
                                &self.snapshot,
                            );
                            if should_enqueue {
                                self.last_autoplayed_track_id = Some(video_id.clone());
                                for radio_track in filter_radio_tracks(
                                    &self.snapshot.queue,
                                    &video_id,
                                    next_q.tracks,
                                ) {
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
                            self.explicit_quit.store(true, Ordering::SeqCst);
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
                            self.desktop_integration = DesktopIntegrationStatus::InstalledUser;
                            self.installed_as_app = true;
                            self.show_toast(msg, false, false);
                        }
                        Err(err) => {
                            self.show_toast(format!("Install failed: {err}"), true, false);
                        }
                    }
                }
                AsyncResult::DesktopAppUninstalled(result) => {
                    self.installing_app = false;
                    match result {
                        Ok(msg) => {
                            self.desktop_integration = DesktopIntegrationStatus::Portable;
                            self.installed_as_app = false;
                            if self.settings.launch_at_login {
                                self.settings.launch_at_login = false;
                                self.persist_settings();
                            }
                            self.show_toast(msg, false, false);
                        }
                        Err(err) => {
                            self.show_toast(format!("Uninstall failed: {err}"), true, false);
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

    fn spawn_warmup_playback(&self) {
        let client = self.client.clone();
        self.rt_handle.spawn(async move {
            client.warmup_playback().await;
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

    fn spawn_track_enrichment(
        &mut self,
        ctx: &egui::Context,
        track: Track,
        enqueue_radio: bool,
        existing_queue: Vec<Track>,
    ) {
        let client = self.client.clone();
        let engine = self.engine.clone();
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

            // Enqueue radio tracks directly into AudioEngineHandle on the Tokio runtime so
            // queue continuation never stalls if the user hides Resona to the tray before
            // the `/next` response returns.
            let mut enqueued_on_tokio = false;
            if enqueue_radio {
                if let Ok(ref next_q) = next_res {
                    enqueued_on_tokio = true;
                    for radio_track in
                        filter_radio_tracks(&existing_queue, &video_id, next_q.tracks.clone())
                    {
                        engine.send(AudioCommand::Enqueue(radio_track));
                    }
                }
            }

            let _ = tx.send(AsyncResult::NextQueueLoaded {
                video_id: video_id.clone(),
                already_enqueued_radio: enqueued_on_tokio,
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
        let si_handle = self.single_instance.handle();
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

            let before_relaunch: Box<dyn FnOnce() + Send> = Box::new(move || {
                si_handle.release();
            });
            let res = updater::download_and_install_update(
                &release,
                Some(inner_tx),
                Some(before_relaunch),
            )
            .await;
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

    fn spawn_uninstall_desktop_app(&mut self, ctx: &egui::Context) {
        if self.installing_app {
            return;
        }
        self.installing_app = true;
        let tx = self.async_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = install::uninstall_app();
            let _ = tx.send(AsyncResult::DesktopAppUninstalled(res));
            ctx.request_repaint();
        });
    }

    fn persist_settings(&mut self) {
        self.volume_save_due = None;
        if !self.demo_mode {
            theme::save_settings(&self.settings);
        }
    }

    fn flush_debounced_volume_save(&mut self, force: bool) {
        if self.demo_mode {
            self.volume_save_due = None;
            return;
        }
        let should_flush = match self.volume_save_due {
            Some(due) => force || Instant::now() >= due,
            None => false,
        };
        if should_flush {
            self.persist_settings();
        }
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
                        NavTab::Settings => NavDestination::Settings,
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
                        self.begin_view_transition();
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
                    self.last_autoplayed_track_id = None;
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
                    let enqueue_radio = self.settings.autoplay_radio;
                    // Keep `pending_radio_for = None` because radio enqueueing happens directly
                    // on Tokio via `spawn_track_enrichment`, preventing any double-enqueue on
                    // `NextQueueLoaded`.
                    self.pending_radio_for = None;
                    self.last_autoplayed_track_id = if enqueue_radio {
                        Some(track.video_id.clone())
                    } else {
                        None
                    };
                    if self.demo_mode {
                        self.last_enriched_track_id = None;
                        self.snapshot.current_track = Some(track.clone());
                        self.snapshot.duration_ms = track.duration_secs.unwrap_or(210) * 1000;
                        self.snapshot.position_ms = 0;
                        self.snapshot.status = PlaybackStatus::Playing;
                    } else {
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
                        let seed_queue = vec![track.clone()];
                        self.engine.send(AudioCommand::PlayTrack {
                            track: track.clone(),
                            queue: seed_queue.clone(),
                            index: 0,
                        });
                        // Kick off radio queue enrichment immediately on Tokio so hiding to
                        // tray right after clicking a song still populates Up Next cleanly.
                        self.spawn_track_enrichment(ctx, track, enqueue_radio, seed_queue);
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
                    self.smooth_progress.on_snapshot(
                        self.snapshot
                            .current_track
                            .as_ref()
                            .map(|t| t.video_id.as_str()),
                        ms,
                        matches!(self.snapshot.status, PlaybackStatus::Playing),
                        true,
                        Instant::now(),
                    );
                    self.cached_position_ms = ms as f64;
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
                        if self.settings.remember_volume {
                            self.settings.saved_volume = clamped;
                            self.settings.saved_muted = self.snapshot.muted;
                            self.volume_save_due = Some(Instant::now() + VOLUME_SAVE_DEBOUNCE);
                        }
                    }
                }
                UiAction::ToggleMute => {
                    self.snapshot.muted = !self.snapshot.muted;
                    if !self.demo_mode {
                        self.engine.send(AudioCommand::ToggleMute);
                        if self.settings.remember_volume {
                            self.settings.saved_volume = self.snapshot.volume;
                            self.settings.saved_muted = self.snapshot.muted;
                            self.persist_settings();
                        }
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
                    if next_status == LikeStatus::Liked {
                        anim::trigger_like_pulse(ctx, &video_id);
                    }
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
                    self.settings.theme_style = style;
                    self.persist_settings();
                }
                UiAction::SetUiScale(scale) => {
                    let clamped = theme::clamp_ui_scale(scale);
                    if (self.settings.ui_scale - clamped).abs() > 1e-4 {
                        self.settings.ui_scale = clamped;
                        ctx.set_zoom_factor(clamped);
                        self.persist_settings();
                        if self.active_tab != NavTab::Settings {
                            self.show_toast(
                                format!("UI scale: {}", theme::format_ui_scale_percent(clamped)),
                                false,
                                false,
                            );
                        }
                        ctx.request_repaint();
                    }
                }
                UiAction::ToggleStylePicker => {
                    self.show_style_picker = !self.show_style_picker;
                }
                UiAction::CloseStylePicker => {
                    self.show_style_picker = false;
                }
                UiAction::SetCloseToTray(enabled) => {
                    self.settings.close_to_tray = enabled;
                    self.persist_settings();
                }
                UiAction::SetAnimationsEnabled(enabled) => {
                    self.settings.animations_enabled = enabled;
                    if !enabled {
                        self.view_transition_started = None;
                    }
                    self.persist_settings();
                }
                UiAction::SetAutoCheckUpdates(enabled) => {
                    self.settings.auto_check_updates = enabled;
                    self.persist_settings();
                }
                UiAction::SetLaunchAtLogin(enabled) => {
                    if self.demo_mode {
                        self.settings.launch_at_login = enabled;
                        self.show_toast(
                            if enabled {
                                "Launch at login enabled"
                            } else {
                                "Launch at login disabled"
                            },
                            false,
                            false,
                        );
                    } else {
                        match install::set_launch_at_login(enabled) {
                            Ok(()) => {
                                self.settings.launch_at_login = enabled;
                                self.persist_settings();
                                self.show_toast(
                                    if enabled {
                                        "Resona will launch at login"
                                    } else {
                                        "Launch at login disabled"
                                    },
                                    false,
                                    false,
                                );
                            }
                            Err(err) => {
                                self.show_toast(
                                    format!("Could not update login autostart: {err}"),
                                    true,
                                    false,
                                );
                            }
                        }
                    }
                }
                UiAction::SetAutoplayRadio(enabled) => {
                    self.settings.autoplay_radio = enabled;
                    if !enabled {
                        self.pending_radio_for = None;
                    }
                    self.persist_settings();
                }
                UiAction::SetRememberVolume(enabled) => {
                    self.settings.remember_volume = enabled;
                    if enabled {
                        self.settings.saved_volume = self.snapshot.volume.clamp(0.0, 1.0);
                        self.settings.saved_muted = self.snapshot.muted;
                    }
                    self.persist_settings();
                }
                UiAction::SetAudioQuality(quality) => {
                    self.settings.audio_quality = quality;
                    self.client.set_audio_quality(quality);
                    self.persist_settings();
                    self.show_toast(
                        format!(
                            "Audio quality set to {} — applies to next track",
                            quality.display_name()
                        ),
                        false,
                        false,
                    );
                }
                UiAction::ClearArtworkCache => {
                    let (textures, palettes) = self.art_cache.clear();
                    let msg = if textures > 0 || palettes > 0 {
                        format!(
                            "Cleared {textures} cached artwork textures and {palettes} palettes"
                        )
                    } else {
                        "Artwork cache is already empty".to_owned()
                    };
                    self.show_toast(msg, false, false);
                    ctx.request_repaint();
                }
                UiAction::OpenConfigFolder => {
                    if self.demo_mode {
                        self.show_toast("Opened configuration directory", false, false);
                    } else {
                        match install::open_config_folder() {
                            Ok(dir) => {
                                self.show_toast(
                                    format!("Opened {}", dir.display()),
                                    false,
                                    false,
                                );
                            }
                            Err(err) => {
                                self.show_toast(
                                    format!("Could not open config folder: {err}"),
                                    true,
                                    false,
                                );
                            }
                        }
                    }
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
                UiAction::UninstallDesktopApp => {
                    if !self.demo_mode {
                        self.spawn_uninstall_desktop_app(ctx);
                    } else {
                        self.desktop_integration = DesktopIntegrationStatus::Portable;
                        self.installed_as_app = false;
                        self.show_toast("Desktop integration removed (demo)", false, false);
                    }
                }
                UiAction::DismissToast => {
                    self.toast = None;
                }
                UiAction::QuitApp => {
                    self.explicit_quit.store(true, Ordering::SeqCst);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    ctx.request_repaint();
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
        // Ctrl+Q (or Cmd+Q) always triggers a true full exit, bypassing close-to-tray.
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Q)) {
            actions.push(UiAction::QuitApp);
            return;
        }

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

        // Ctrl+F focuses Search, Ctrl+, opens Settings, and Ctrl++/-/0 zooms UI from anywhere
        // (unless auth modal is open).
        if !self.auth_modal.open {
            let mut global_cmd_consumed = false;
            ctx.input(|i| {
                if i.modifiers.command && i.key_pressed(egui::Key::F) {
                    actions.push(UiAction::Navigate(NavTab::Search));
                    global_cmd_consumed = true;
                } else if i.modifiers.command && i.key_pressed(egui::Key::Comma) {
                    actions.push(UiAction::Navigate(NavTab::Settings));
                    global_cmd_consumed = true;
                } else if let Some(next_scale) = resolve_zoom_shortcut(
                    self.settings.ui_scale,
                    i.modifiers.command && !i.modifiers.alt,
                    i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals),
                    i.key_pressed(egui::Key::Minus),
                    i.key_pressed(egui::Key::Num0),
                ) {
                    actions.push(UiAction::SetUiScale(next_scale));
                    global_cmd_consumed = true;
                }
            });
            if global_cmd_consumed {
                return;
            }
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
            let no_mods = !i.modifiers.alt && !i.modifiers.command;
            let no_mods_strict = no_mods && !i.modifiers.shift;

            if no_mods && i.key_pressed(egui::Key::Space) {
                actions.push(UiAction::TogglePlayPause);
            }
            if i.modifiers.command && !i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft) {
                actions.push(UiAction::PrevTrack);
            } else if no_mods && i.key_pressed(egui::Key::ArrowLeft) {
                actions.push(UiAction::SeekMs(pos.saturating_sub(5_000)));
            }
            if i.modifiers.command && !i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight) {
                actions.push(UiAction::NextTrack);
            } else if no_mods && i.key_pressed(egui::Key::ArrowRight) {
                let target = pos.saturating_add(5_000);
                let clamped = if dur > 0 { target.min(dur) } else { target };
                actions.push(UiAction::SeekMs(clamped));
            }
            if no_mods && i.key_pressed(egui::Key::ArrowUp) {
                actions.push(UiAction::SetVolume((vol + 0.05).clamp(0.0, 1.0)));
            }
            if no_mods && i.key_pressed(egui::Key::ArrowDown) {
                actions.push(UiAction::SetVolume((vol - 0.05).clamp(0.0, 1.0)));
            }
            if no_mods_strict && i.key_pressed(egui::Key::M) {
                actions.push(UiAction::ToggleMute);
            }
            if no_mods_strict && i.key_pressed(egui::Key::L) {
                actions.push(UiAction::ToggleKaraokePanel);
            }
            if no_mods_strict && i.key_pressed(egui::Key::Q) {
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
        let remaining = toast.expires_at.saturating_duration_since(now);
        let (alpha, slide_y, _) = anim::toast_anim_state(
            toast.created_at.elapsed(),
            remaining,
            self.settings.animations_enabled,
            self.screenshot.is_active(),
        );

        let max_toast_width = (ctx.content_rect().width() - 48.0).clamp(240.0, 560.0);

        egui::Area::new(egui::Id::new("toast_overlay"))
            .anchor(
                Align2::RIGHT_BOTTOM,
                Vec2::new(-20.0, -(theme::PLAYER_BAR_HEIGHT + 16.0) + slide_y),
            )
            .order(egui::Order::Foreground)
            .fade_in(false)
            .show(ctx, |ui| {
                ui.multiply_opacity(alpha);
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
            self.explicit_quit.store(true, Ordering::SeqCst);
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
                self.explicit_quit.store(true, Ordering::SeqCst);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Strict zero-waste repaint policy designed for CS2 / low-CPU gaming background playback.
    /// Continuous playback animations are strictly gated on `is_playing && focused && visible && animations_enabled`.
    fn schedule_repaint(&self, ctx: &egui::Context) {
        if self.explicit_quit.load(Ordering::SeqCst) {
            ctx.request_repaint();
            return;
        }

        if self.screenshot.is_active() {
            ctx.request_repaint();
            return;
        }

        // Minimized or hidden in tray -> ZERO scheduled repaints (0.00% GPU / 0.00% UI CPU while gaming!).
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if minimized
            || self.window_hidden.load(Ordering::Relaxed)
            || !anim::is_window_visible(ctx)
        {
            return;
        }

        let focused = anim::is_window_focused(ctx);
        let animations_enabled = self.settings.animations_enabled;
        let is_playing = matches!(self.snapshot.status, PlaybackStatus::Playing);
        let is_buffering = matches!(self.snapshot.status, PlaybackStatus::Buffering);

        // 1. Short finite one-shot UI transitions (strictly bounded, 0 repaints once settled).
        let has_finite_transition = animations_enabled
            && (self.dynamic_theme.is_transitioning()
                || self.view_transition_started.is_some()
                || anim::has_active_like_pulse(ctx));
        if has_finite_transition {
            ctx.request_repaint_after(anim::TRANSITION_REPAINT_INTERVAL);
            return;
        }

        // 2. Bounded continuous playback animation (~42 FPS):
        //    STRICTLY pauses (zero continuous repaints) when unfocused, paused, hidden, or disabled.
        if anim::should_schedule_playing_repaint(ctx, is_playing, animations_enabled) {
            ctx.request_repaint_after(anim::PLAYING_REPAINT_INTERVAL);
            return;
        }

        // 3. Loading spinners / buffering indicator: only spin while focused & visible.
        if focused && (is_buffering || self.has_active_spinner()) {
            ctx.request_repaint_after(Duration::from_millis(66));
            return;
        }

        // 4. Toast enter/exit fade & debounced volume persistence one-shot wakes
        //    (take the earliest due wake so `volume_save_due` still fires during an active toast).
        let now = Instant::now();
        let toast_delay = self.toast.as_ref().map(|toast| {
            if now >= toast.expires_at {
                return Duration::ZERO;
            }
            let remaining = toast.expires_at - now;
            let (_, _, toast_animating) = anim::toast_anim_state(
                toast.created_at.elapsed(),
                remaining,
                animations_enabled,
                false,
            );
            if toast_animating {
                anim::TRANSITION_REPAINT_INTERVAL
            } else if animations_enabled && remaining > anim::TOAST_EXIT_DURATION {
                remaining - anim::TOAST_EXIT_DURATION
            } else {
                remaining
            }
        });
        let volume_delay = self
            .volume_save_due
            .map(|due| due.saturating_duration_since(now));

        if let Some(delay) = combine_one_shot_repaint_delays(toast_delay, volume_delay) {
            if delay.is_zero() {
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(delay);
            }
        }
        // When Paused / Stopped / Unfocused / Animations disabled: ZERO continuous repaints!
    }

    fn render_active_view(&mut self, ui: &mut egui::Ui, actions: &mut Vec<UiAction>) {
        match self.active_tab {
            NavTab::Discover => views::home::render(self, ui, actions),
            NavTab::LikedSongs => views::liked::render(self, ui, actions),
            NavTab::Playlists => views::playlists::render(self, ui, actions),
            NavTab::Search => views::search::render(self, ui, actions),
            NavTab::Karaoke => views::lyrics::render_full(self, ui, actions),
            NavTab::Artist => views::artist::render(self, ui, actions),
            NavTab::Settings => views::settings::render(self, ui, actions),
        }
    }
}

impl eframe::App for YtMusicApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let (minimized, focused, close_requested) = ctx.input(|i| {
            let vp = i.viewport();
            (
                vp.minimized.unwrap_or(false),
                vp.focused.unwrap_or(false),
                vp.close_requested(),
            )
        });

        // Handle explicit quit (from tray "Quit Resona", Ctrl+Q, updater, or screenshot) or
        // intercept window close button when `close_to_tray` is active.
        if self.explicit_quit.load(Ordering::SeqCst) {
            if !close_requested {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx.request_repaint();
            }
        } else if close_requested {
            match tray::evaluate_close_request(
                self.settings.close_to_tray,
                self.tray.is_available(),
                false,
                self.screenshot.is_active(),
            ) {
                CloseDecision::HideToTray => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    self.tray.mark_window_hidden(&self.snapshot);
                    self.tray.wake_target().hide_window();
                }
                CloseDecision::AllowClose => {}
            }
        }

        let prev_minimized = self.window_minimized.swap(minimized, Ordering::Relaxed);
        // If the window was restored externally (e.g. dock/taskbar/Alt+Tab rather than tray),
        // reconcile `window_hidden` after a brief grace window so tray menu returns to "Hide Resona".
        if self.window_hidden.load(Ordering::SeqCst)
            && !close_requested
            && focused
            && !minimized
            && self
                .tray
                .elapsed_since_hide()
                .is_some_and(|d| d > Duration::from_millis(500))
        {
            self.tray.mark_window_shown(&self.snapshot);
        } else if prev_minimized != minimized {
            self.tray.sync_from_snapshot(&self.snapshot);
        }

        let window_visible = !minimized && !self.window_hidden.load(Ordering::Relaxed);
        let suppress_anim = !window_visible;
        self.flush_debounced_volume_save(suppress_anim);
        self.sync_audio_state(ctx);
        let is_playing = matches!(self.snapshot.status, PlaybackStatus::Playing);
        anim::sync_frame_state(
            ctx,
            self.settings.animations_enabled,
            self.screenshot.is_active(),
            window_visible,
        );

        let smooth_progress_active = !self.demo_mode
            && anim::should_animate_playing(ctx, is_playing, self.settings.animations_enabled);
        self.cached_position_ms = self.smooth_progress.sample_ms(
            self.snapshot.duration_ms,
            is_playing,
            smooth_progress_active,
            Instant::now(),
        );

        self.drain_async_results(ctx);
        self.art_cache.poll(ctx);
        self.sync_dynamic_theme(ctx, suppress_anim);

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

        // 4. Primary content canvas with album-art-matched ambient wash & crisp ~130ms view fade
        let palette = self.palette();
        egui::CentralPanel::default()
            .frame(Frame::new().fill(palette.bg_canvas).inner_margin(Margin::ZERO))
            .show(ctx, |ui| {
                let full_rect = ui.max_rect();
                theme::paint_canvas_ambient_wash(ui.painter(), full_rect, &palette);

                let (view_opacity, view_offset_y, transition_active) =
                    if let Some(started) = self.view_transition_started {
                        let state = anim::view_transition_state(
                            started.elapsed(),
                            self.settings.animations_enabled,
                            self.screenshot.is_active(),
                        );
                        if !state.2 {
                            self.view_transition_started = None;
                        }
                        state
                    } else {
                        (1.0, 0.0, false)
                    };

                if transition_active {
                    let shifted = full_rect.translate(Vec2::new(0.0, view_offset_y));
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(shifted));
                    child.set_clip_rect(full_rect.intersect(ui.clip_rect()));
                    child.multiply_opacity(view_opacity);
                    self.render_active_view(&mut child, &mut actions);
                } else {
                    self.render_active_view(ui, &mut actions);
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
        self.flush_debounced_volume_save(true);
        self.cancel_browser_sign_in();
        self.single_instance.release();
        self.tray.shutdown();
        self.engine.send(AudioCommand::Shutdown);
    }
}

/// Resolves `Ctrl++` (`Ctrl+=`), `Ctrl+-`, and `Ctrl+0` into the next persistent UI scale target.
fn resolve_zoom_shortcut(
    current_scale: f32,
    command_active: bool,
    zoom_in_pressed: bool,
    zoom_out_pressed: bool,
    reset_pressed: bool,
) -> Option<f32> {
    if !command_active {
        return None;
    }
    if zoom_in_pressed {
        Some(theme::step_ui_scale(current_scale, 1))
    } else if zoom_out_pressed {
        Some(theme::step_ui_scale(current_scale, -1))
    } else if reset_pressed {
        Some(theme::UI_SCALE_DEFAULT)
    } else {
        None
    }
}

/// Selects the earliest non-`None` one-shot wake delay across concurrent toast and debounced
/// persistence timers so neither starves the other while preserving zero idle polling.
fn combine_one_shot_repaint_delays(
    toast_delay: Option<Duration>,
    volume_save_delay: Option<Duration>,
) -> Option<Duration> {
    match (toast_delay, volume_save_delay) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// Decides whether radio tracks returned by `/next` should be appended to the queue.
fn should_enqueue_radio_tracks(
    autoplay_radio: bool,
    pending_radio_for: Option<&str>,
    last_autoplayed_track_id: Option<&str>,
    video_id: &str,
    snapshot: &PlaybackSnapshot,
) -> bool {
    if !autoplay_radio {
        return false;
    }
    if pending_radio_for == Some(video_id) {
        return true;
    }
    if snapshot.repeat != RepeatMode::Off {
        return false;
    }
    if last_autoplayed_track_id == Some(video_id) {
        return false;
    }
    let is_current = snapshot
        .current_track
        .as_ref()
        .is_some_and(|t| t.video_id == video_id);
    let at_queue_end = !snapshot.queue.is_empty()
        && snapshot.queue_index == Some(snapshot.queue.len() - 1);
    is_current && at_queue_end
}

/// Deduplicates incoming radio tracks against the active queue and caps batch length.
fn filter_radio_tracks(
    existing_queue: &[Track],
    seed_video_id: &str,
    incoming: Vec<Track>,
) -> Vec<Track> {
    let mut seen: HashSet<String> = existing_queue
        .iter()
        .map(|t| t.video_id.clone())
        .collect();
    seen.insert(seed_video_id.to_owned());

    let mut out = Vec::new();
    for track in incoming {
        if seen.insert(track.video_id.clone()) {
            out.push(track);
            if out.len() >= MAX_AUTOPLAY_RADIO_TRACKS {
                break;
            }
        }
    }
    out
}

/// Event-driven Tokio bridge that keeps system tray metadata continuously synchronized
/// (even while hidden/minimized) and wakes the UI thread when visible — suppressed while
/// minimized or hidden in tray for 0% CS2 overhead.
fn spawn_audio_wake_bridge(
    rt_handle: &Handle,
    mut snapshot_rx: watch::Receiver<PlaybackSnapshot>,
    mut event_rx: broadcast::Receiver<AudioEvent>,
    ctx: egui::Context,
    window_minimized: Arc<AtomicBool>,
    window_hidden: Arc<AtomicBool>,
    tray: TrayController,
) {
    rt_handle.spawn(async move {
        loop {
            tokio::select! {
                res = snapshot_rx.changed() => {
                    if res.is_err() {
                        break;
                    }
                    let snap = snapshot_rx.borrow_and_update().clone();
                    tray.sync_from_snapshot(&snap);
                    if !window_minimized.load(Ordering::Relaxed)
                        && !window_hidden.load(Ordering::Relaxed)
                    {
                        ctx.request_repaint();
                    }
                }
                res = event_rx.recv() => {
                    match res {
                        Ok(AudioEvent::Snapshot(_)) => {}
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                            if !window_minimized.load(Ordering::Relaxed)
                                && !window_hidden.load(Ordering::Relaxed)
                            {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn stub_track(id: &str) -> Track {
        Track {
            video_id: id.to_owned(),
            title: format!("Track {id}"),
            ..Track::default()
        }
    }

    #[test]
    fn autoplay_radio_gating_respects_setting_and_repeat_mode() {
        let t1 = stub_track("v1");
        let t2 = stub_track("v2");
        let snapshot_end = PlaybackSnapshot {
            current_track: Some(t2.clone()),
            queue: vec![t1.clone(), t2.clone()],
            queue_index: Some(1),
            repeat: RepeatMode::Off,
            ..PlaybackSnapshot::default()
        };

        // Disabled -> never enqueues, even when pending_radio_for matches
        assert!(!should_enqueue_radio_tracks(
            false,
            Some("v2"),
            None,
            "v2",
            &snapshot_end
        ));

        // Enabled + pending radio -> enqueues
        assert!(should_enqueue_radio_tracks(
            true,
            Some("v2"),
            None,
            "v2",
            &snapshot_end
        ));

        // Enabled + at end of queue with RepeatMode::Off -> enqueues
        assert!(should_enqueue_radio_tracks(
            true,
            None,
            None,
            "v2",
            &snapshot_end
        ));

        // Already autoplayed for same tail track -> does not duplicate
        assert!(!should_enqueue_radio_tracks(
            true,
            None,
            Some("v2"),
            "v2",
            &snapshot_end
        ));

        // Repeat All enabled -> does not pollute repeating playlist with radio tracks
        let mut repeating = snapshot_end.clone();
        repeating.repeat = RepeatMode::All;
        assert!(!should_enqueue_radio_tracks(
            true,
            None,
            None,
            "v2",
            &repeating
        ));

        // Middle of queue (not last track) -> does not append early
        let mid_queue = PlaybackSnapshot {
            current_track: Some(t1.clone()),
            queue: vec![t1, t2],
            queue_index: Some(0),
            repeat: RepeatMode::Off,
            ..PlaybackSnapshot::default()
        };
        assert!(!should_enqueue_radio_tracks(
            true,
            None,
            None,
            "v1",
            &mid_queue
        ));
    }

    #[test]
    fn filter_radio_tracks_deduplicates_against_queue_and_seed() {
        let queue = vec![stub_track("v1"), stub_track("v2")];
        let incoming = vec![
            stub_track("v2"),
            stub_track("v3"),
            stub_track("v1"),
            stub_track("v3"),
            stub_track("v4"),
        ];
        let filtered = filter_radio_tracks(&queue, "v2", incoming);
        let ids: Vec<&str> = filtered.iter().map(|t| t.video_id.as_str()).collect();
        assert_eq!(ids, vec!["v3", "v4"]);
    }

    #[test]
    fn combine_one_shot_repaint_delays_picks_earliest_active_timer() {
        assert_eq!(combine_one_shot_repaint_delays(None, None), None);
        assert_eq!(
            combine_one_shot_repaint_delays(Some(Duration::from_secs(3)), None),
            Some(Duration::from_secs(3))
        );
        assert_eq!(
            combine_one_shot_repaint_delays(None, Some(Duration::from_millis(400))),
            Some(Duration::from_millis(400))
        );
        // Volume debounce (400ms) must fire ahead of a concurrent 3.5s toast sleep.
        assert_eq!(
            combine_one_shot_repaint_delays(
                Some(Duration::from_millis(3500)),
                Some(Duration::from_millis(400)),
            ),
            Some(Duration::from_millis(400))
        );
        // Active toast enter/exit frame (16ms) wakes ahead of a 400ms volume debounce.
        assert_eq!(
            combine_one_shot_repaint_delays(
                Some(Duration::from_millis(16)),
                Some(Duration::from_millis(400)),
            ),
            Some(Duration::from_millis(16))
        );
    }

    #[test]
    fn keyboard_zoom_shortcut_steps_and_resets_ui_scale() {
        // Without Ctrl/Cmd modifier -> ignored
        assert_eq!(resolve_zoom_shortcut(1.0, false, true, false, false), None);
        assert_eq!(resolve_zoom_shortcut(1.0, false, false, true, false), None);
        assert_eq!(resolve_zoom_shortcut(1.25, false, false, false, true), None);

        // With Ctrl/Cmd -> steps cleanly across presets and resets on Ctrl+0
        assert_eq!(
            resolve_zoom_shortcut(1.0, true, true, false, false),
            Some(1.15)
        );
        assert_eq!(
            resolve_zoom_shortcut(1.15, true, true, false, false),
            Some(1.25)
        );
        assert_eq!(
            resolve_zoom_shortcut(1.50, true, true, false, false),
            Some(1.50)
        );
        assert_eq!(
            resolve_zoom_shortcut(1.25, true, false, true, false),
            Some(1.15)
        );
        assert_eq!(
            resolve_zoom_shortcut(0.90, true, false, true, false),
            Some(0.90)
        );
        assert_eq!(
            resolve_zoom_shortcut(1.40, true, false, false, true),
            Some(theme::UI_SCALE_DEFAULT)
        );
    }
}

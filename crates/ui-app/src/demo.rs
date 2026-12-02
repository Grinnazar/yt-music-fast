use ytm_core::{
    AccountInfo, HomeFeed, HomeItem, HomeSection, LikeStatus, LyricLine, Lyrics, LyricsSource,
    PlaybackSnapshot, PlaybackStatus, PlaylistDetail, PlaylistSummary, RepeatMode, SearchResults,
    Track,
};

/// Explicit CLI-only demo screen selector for deterministic verifier screenshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemoView {
    Home,
    Liked,
    Playlists,
    Karaoke,
    Auth,
}

impl DemoView {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "home" | "discover" => Some(Self::Home),
            "liked" | "liked-songs" => Some(Self::Liked),
            "playlists" | "playlist" => Some(Self::Playlists),
            "karaoke" | "lyrics" => Some(Self::Karaoke),
            "auth" | "login" | "signin" => Some(Self::Auth),
            _ => None,
        }
    }
}

/// Complete deterministic demo payload (ONLY used when `--demo-view` is passed on CLI).
pub struct DemoSeed {
    pub account: AccountInfo,
    pub home_feed: HomeFeed,
    pub explore_feed: HomeFeed,
    pub liked_songs: PlaylistDetail,
    pub playlists: Vec<PlaylistSummary>,
    pub search_results: SearchResults,
    pub snapshot: PlaybackSnapshot,
    pub lyrics: Lyrics,
}

fn track(
    id: &str,
    title: &str,
    artists: &[&str],
    album: &str,
    duration_secs: u64,
    art: &str,
    like_status: LikeStatus,
) -> Track {
    Track {
        video_id: id.to_owned(),
        title: title.to_owned(),
        artists: artists.iter().map(|s| (*s).to_owned()).collect(),
        album: Some(album.to_owned()),
        duration_secs: Some(duration_secs),
        thumbnail_url: Some(format!("demo://{art}")),
        like_status,
        playlist_id: None,
        set_video_id: None,
    }
}

fn playlist(
    browse_id: &str,
    title: &str,
    subtitle: &str,
    count: &str,
    art: &str,
) -> PlaylistSummary {
    PlaylistSummary {
        browse_id: browse_id.to_owned(),
        playlist_id: browse_id.trim_start_matches("VL").to_owned(),
        title: title.to_owned(),
        subtitle: subtitle.to_owned(),
        track_count: Some(count.to_owned()),
        thumbnail_url: Some(format!("demo://{art}")),
    }
}

/// Builds a rich, realistic demo dataset including accented and Cyrillic/CJK titles.
pub fn build_demo_seed() -> DemoSeed {
    let t1 = track(
        "demo_midnight_city",
        "Midnight Horizon (Studio Edit)",
        &["Nora Vance", "Kaito"],
        "Obsidian Nights",
        243,
        "midnight_horizon",
        LikeStatus::Liked,
    );
    let t2 = track(
        "demo_neon_pulse",
        "Neon Pulse",
        &["Mireille"],
        "Afterhours Vol. 2",
        214,
        "neon_pulse",
        LikeStatus::Liked,
    );
    let t3 = track(
        "demo_solaris",
        "Solaris Drift",
        &["Kieran & The Echoes"],
        "Low Orbit",
        268,
        "solaris_drift",
        LikeStatus::Indifferent,
    );
    let t4 = track(
        "demo_nocturne",
        "Ночной Город (Nocturne)",
        &["Северный Ветер"],
        "Тихий Эфир",
        197,
        "nocturne_ru",
        LikeStatus::Liked,
    );
    let t5 = track(
        "demo_tokyo_rain",
        "Shibuya Rain — 渋谷の雨",
        &["Haruka Sato"],
        "Late Train Home",
        231,
        "shibuya_rain",
        LikeStatus::Liked,
    );
    let t6 = track(
        "demo_velvet_static",
        "Velvet Static",
        &["Céline Moreau"],
        "Chromatic",
        185,
        "velvet_static",
        LikeStatus::Indifferent,
    );
    let t7 = track(
        "demo_mirage",
        "Glass Mirage",
        &["Taro & June"],
        "Refraction",
        252,
        "glass_mirage",
        LikeStatus::Liked,
    );
    let t8 = track(
        "demo_overdrive",
        "Analog Overdrive",
        &["Riftline"],
        "Clutch Sessions",
        206,
        "analog_overdrive",
        LikeStatus::Liked,
    );
    let t9 = track(
        "demo_amber",
        "Amber Telemetry",
        &["Soren Lind"],
        "Nordic Tape",
        228,
        "amber_telemetry",
        LikeStatus::Liked,
    );
    let t10 = track(
        "demo_starlight",
        "Starlight Boulevard",
        &["Luna Park"],
        "Midnight Signals",
        240,
        "starlight_blvd",
        LikeStatus::Liked,
    );

    let pl1 = playlist(
        "VLPL_FOCUS",
        "Deep Focus & Clutch",
        "Synthwave, chillstep & zero-distraction beats",
        "42 songs",
        "pl_focus",
    );
    let pl2 = playlist(
        "VLPL_MIDNIGHT",
        "Obsidian Late Night",
        "Curated dark electronic & downtempo",
        "36 songs",
        "pl_midnight",
    );
    let pl3 = playlist(
        "VLPL_LOFI",
        "Analog Lo-Fi Studio",
        "Warm tape hiss & mellow keys",
        "58 songs",
        "pl_lofi",
    );
    let pl4 = playlist(
        "VLPL_DRIVE",
        "Highway 2 AM",
        "Retrowave, dream pop & neon guitars",
        "29 songs",
        "pl_drive",
    );
    let pl5 = playlist(
        "VLPL_INDIE",
        "Nordic Indie Acoustic",
        "Crisp studio sessions from Stockholm & Oslo",
        "31 songs",
        "pl_indie",
    );
    let pl6 = playlist(
        "VLPL_JAPAN",
        "Tokyo City Pop Essentials",
        "80s grooves & modern Shibuya revival",
        "44 songs",
        "pl_tokyo",
    );

    let home_feed = HomeFeed {
        sections: vec![
            HomeSection {
                title: "Quick Picks".to_owned(),
                items: vec![
                    HomeItem::Track(t1.clone()),
                    HomeItem::Track(t2.clone()),
                    HomeItem::Track(t3.clone()),
                    HomeItem::Track(t4.clone()),
                    HomeItem::Track(t5.clone()),
                    HomeItem::Track(t6.clone()),
                ],
            },
            HomeSection {
                title: "Curated Mixes For You".to_owned(),
                items: vec![
                    HomeItem::Playlist(pl1.clone()),
                    HomeItem::Playlist(pl2.clone()),
                    HomeItem::Playlist(pl3.clone()),
                    HomeItem::Playlist(pl4.clone()),
                    HomeItem::Playlist(pl5.clone()),
                    HomeItem::Playlist(pl6.clone()),
                ],
            },
            HomeSection {
                title: "Listen Again".to_owned(),
                items: vec![
                    HomeItem::Track(t7.clone()),
                    HomeItem::Track(t8.clone()),
                    HomeItem::Track(t9.clone()),
                    HomeItem::Track(t10.clone()),
                    HomeItem::Track(t2.clone()),
                    HomeItem::Track(t5.clone()),
                ],
            },
        ],
        continuation: None,
    };

    let explore_feed = HomeFeed {
        sections: vec![
            HomeSection {
                title: "New Studio Releases".to_owned(),
                items: vec![
                    HomeItem::Track(t8.clone()),
                    HomeItem::Track(t7.clone()),
                    HomeItem::Track(t5.clone()),
                    HomeItem::Track(t6.clone()),
                ],
            },
            HomeSection {
                title: "Moods & Genres".to_owned(),
                items: vec![
                    HomeItem::Playlist(pl4.clone()),
                    HomeItem::Playlist(pl6.clone()),
                    HomeItem::Playlist(pl5.clone()),
                    HomeItem::Playlist(pl2.clone()),
                ],
            },
        ],
        continuation: None,
    };

    let liked_tracks = vec![
        t1.clone(),
        t2.clone(),
        t4.clone(),
        t5.clone(),
        t7.clone(),
        t8.clone(),
        t9.clone(),
        t10.clone(),
    ];

    let liked_songs = PlaylistDetail {
        browse_id: "VLLM".to_owned(),
        title: "Liked Songs".to_owned(),
        subtitle: "Your personal YouTube Music favorites".to_owned(),
        description: Some("Synced directly with your YouTube Music library.".to_owned()),
        thumbnail_url: t1.thumbnail_url.clone(),
        tracks: liked_tracks.clone(),
        continuation: Some("demo_more_liked".to_owned()),
    };

    let playlists = vec![pl1.clone(), pl2.clone(), pl3.clone(), pl4, pl5, pl6];

    let search_results = SearchResults {
        top_result: Some(HomeItem::Track(t1.clone())),
        tracks: vec![t1.clone(), t2.clone(), t3.clone(), t4.clone(), t5.clone()],
        playlists: vec![pl1, pl2, pl3],
    };

    let queue = vec![
        t1.clone(),
        t2,
        t3,
        t4,
        t5,
        t6,
        t7,
        t8,
    ];

    let snapshot = PlaybackSnapshot {
        status: PlaybackStatus::Playing,
        current_track: Some(t1),
        // Mid-line inside active lyric line (46_500..51_800 => ~48% sweep progress!)
        position_ms: 49_050,
        duration_ms: 243_000,
        volume: 0.82,
        muted: false,
        shuffle: false,
        repeat: RepeatMode::All,
        queue,
        queue_index: Some(0),
        buffered_bytes: 3_145_728,
    };

    let lyrics = Lyrics::Synced {
        source: LyricsSource::YouTubeMusic,
        lines: vec![
            LyricLine {
                start_ms: 14_000,
                end_ms: 19_500,
                text: "City lights dissolve into the glass tonight".to_owned(),
            },
            LyricLine {
                start_ms: 19_500,
                end_ms: 25_000,
                text: "Static on the dashboard keeping quiet time".to_owned(),
            },
            LyricLine {
                start_ms: 25_000,
                end_ms: 30_800,
                text: "Every crimson signal fades behind the rain".to_owned(),
            },
            LyricLine {
                start_ms: 30_800,
                end_ms: 36_200,
                text: "Tracing out the skyline while we drift away".to_owned(),
            },
            LyricLine {
                start_ms: 36_200,
                end_ms: 40_500,
                text: "♪".to_owned(),
            },
            LyricLine {
                start_ms: 40_500,
                end_ms: 46_500,
                text: "Hold the frequency until the morning breaks".to_owned(),
            },
            LyricLine {
                start_ms: 46_500,
                end_ms: 51_800,
                text: "Chasing midnight horizons across the neon haze".to_owned(),
            },
            LyricLine {
                start_ms: 51_800,
                end_ms: 57_400,
                text: "We are weightless in the glow of every sound".to_owned(),
            },
            LyricLine {
                start_ms: 57_400,
                end_ms: 63_000,
                text: "Turn the volume up and let the world slow down".to_owned(),
            },
            LyricLine {
                start_ms: 63_000,
                end_ms: 68_500,
                text: "Echoes on the highway pull us back in line".to_owned(),
            },
            LyricLine {
                start_ms: 68_500,
                end_ms: 74_200,
                text: "Shadows dancing softly in the silver shine".to_owned(),
            },
            LyricLine {
                start_ms: 74_200,
                end_ms: 80_000,
                text: "No one else can hear the rhythm that we found".to_owned(),
            },
        ],
    };

    DemoSeed {
        account: AccountInfo {
            name: "Alex Mercer".to_owned(),
            handle: Some("@alexmercer".to_owned()),
            avatar_url: Some("demo://avatar_alex".to_owned()),
        },
        home_feed,
        explore_feed,
        liked_songs,
        playlists,
        search_results,
        snapshot,
        lyrics,
    }
}

use std::collections::HashMap;

use ytm_core::{
    AccountInfo, ArtistDetail, ArtistRef, ArtistSummary, HomeFeed, HomeItem, HomeSection,
    LikeStatus, LyricLine, Lyrics, LyricsSource, PlaybackSnapshot, PlaybackStatus, PlaylistDetail,
    PlaylistSummary, RepeatMode, SearchResults, Track,
};

/// Explicit CLI-only demo screen selector for deterministic verifier screenshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemoView {
    Home,
    Liked,
    Playlists,
    Search,
    Karaoke,
    Artist,
    Auth,
    Style,
    Settings,
}

impl DemoView {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "home" | "discover" => Some(Self::Home),
            "liked" | "liked-songs" => Some(Self::Liked),
            "playlists" | "playlist" => Some(Self::Playlists),
            "search" => Some(Self::Search),
            "karaoke" | "lyrics" => Some(Self::Karaoke),
            "artist" => Some(Self::Artist),
            "auth" | "login" | "signin" => Some(Self::Auth),
            "style" | "theme" | "styles" => Some(Self::Style),
            "settings" | "prefs" | "preferences" => Some(Self::Settings),
            _ => None,
        }
    }
}

/// Optional CLI demo album-cover color override to verify dynamic album-art theme adaptation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemoCover {
    Indigo,
    Emerald,
    Amber,
    Crimson,
    Magenta,
    Cyan,
    Teal,
    Violet,
    Black,
    Silver,
}

impl DemoCover {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "indigo" | "cobalt" | "blue" => Some(Self::Indigo),
            "emerald" | "green" | "mint" => Some(Self::Emerald),
            "amber" | "gold" | "orange" => Some(Self::Amber),
            "crimson" | "coral" | "red" => Some(Self::Crimson),
            "magenta" | "pink" => Some(Self::Magenta),
            "cyan" => Some(Self::Cyan),
            "teal" => Some(Self::Teal),
            "violet" | "purple" | "amethyst" => Some(Self::Violet),
            "black" | "noir" | "amoled" => Some(Self::Black),
            "silver" | "mono" | "platinum" | "white" => Some(Self::Silver),
            _ => None,
        }
    }

    pub fn demo_url(self) -> &'static str {
        match self {
            Self::Indigo => "demo://cobalt_midnight_horizon",
            Self::Emerald => "demo://emerald_shibuya_rain",
            Self::Amber => "demo://amber_solaris_drift",
            Self::Crimson => "demo://crimson_analog_overdrive",
            Self::Magenta => "demo://magenta_neon_pulse",
            Self::Cyan => "demo://cyan_nocturne_city",
            Self::Teal => "demo://teal_deep_wave",
            Self::Violet => "demo://violet_nora_starlight",
            Self::Black => "demo://black_void_monolith",
            Self::Silver => "demo://silver_platinum_edition",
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
    pub featured_artist: ArtistDetail,
    pub artists_by_id: HashMap<String, ArtistDetail>,
}

fn artist_ref(name: &str, browse_id: &str) -> ArtistRef {
    ArtistRef {
        name: name.to_owned(),
        browse_id: Some(browse_id.to_owned()),
    }
}

#[allow(clippy::too_many_arguments)]
fn track(
    id: &str,
    title: &str,
    artist_links: &[(&str, &str)],
    album: &str,
    duration_secs: u64,
    art: &str,
    like_status: LikeStatus,
) -> Track {
    Track {
        video_id: id.to_owned(),
        title: title.to_owned(),
        artists: artist_links.iter().map(|(n, _)| (*n).to_owned()).collect(),
        artist_refs: artist_links
            .iter()
            .map(|(n, bid)| artist_ref(n, bid))
            .collect(),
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
    artists: &[(&str, &str)],
) -> PlaylistSummary {
    PlaylistSummary {
        browse_id: browse_id.to_owned(),
        playlist_id: browse_id.trim_start_matches("VL").to_owned(),
        title: title.to_owned(),
        subtitle: subtitle.to_owned(),
        track_count: Some(count.to_owned()),
        thumbnail_url: Some(format!("demo://{art}")),
        artist_refs: artists.iter().map(|(n, bid)| artist_ref(n, bid)).collect(),
    }
}

fn artist_summary(browse_id: &str, name: &str, subtitle: &str, art: &str) -> ArtistSummary {
    ArtistSummary {
        browse_id: browse_id.to_owned(),
        name: name.to_owned(),
        subtitle: subtitle.to_owned(),
        thumbnail_url: Some(format!("demo://{art}")),
    }
}

/// Builds a rich, realistic demo dataset with distinct vivid procedural covers,
/// clickable `artist_refs`, Unicode titles, and full `ArtistDetail` pages.
pub fn build_demo_seed() -> DemoSeed {
    let t1 = track(
        "demo_midnight_city",
        "Midnight Horizon (Studio Edit)",
        &[
            ("Nora Vance", "UC_DEMO_NORA_VANCE"),
            ("Kaito", "UC_DEMO_KAITO"),
        ],
        "Obsidian Nights",
        243,
        "cobalt_midnight_horizon",
        LikeStatus::Liked,
    );
    let t2 = track(
        "demo_neon_pulse",
        "Neon Pulse",
        &[("Mireille", "UC_DEMO_MIREILLE")],
        "Afterhours Vol. 2",
        214,
        "magenta_neon_pulse",
        LikeStatus::Liked,
    );
    let t3 = track(
        "demo_solaris",
        "Solaris Drift",
        &[("Kieran & The Echoes", "UC_DEMO_KIERAN")],
        "Low Orbit",
        268,
        "amber_solaris_drift",
        LikeStatus::Indifferent,
    );
    let t4 = track(
        "demo_nocturne",
        "Ночной Город (Nocturne)",
        &[("Северный Ветер", "UC_DEMO_SEVERNY")],
        "Тихий Эфир",
        197,
        "cyan_nocturne_ru",
        LikeStatus::Liked,
    );
    let t5 = track(
        "demo_tokyo_rain",
        "Shibuya Rain — 渋谷の雨",
        &[("Haruka Sato", "UC_DEMO_HARUKA")],
        "Late Train Home",
        231,
        "emerald_shibuya_rain",
        LikeStatus::Liked,
    );
    let t6 = track(
        "demo_velvet_static",
        "Velvet Static",
        &[
            ("Nora Vance", "UC_DEMO_NORA_VANCE"),
            ("Céline Moreau", "UC_DEMO_CELINE"),
        ],
        "Chromatic",
        185,
        "magenta_velvet_static",
        LikeStatus::Indifferent,
    );
    let t7 = track(
        "demo_mirage",
        "Glass Mirage",
        &[
            ("Nora Vance", "UC_DEMO_NORA_VANCE"),
            ("Taro & June", "UC_DEMO_TARO"),
        ],
        "Refraction",
        252,
        "emerald_glass_mirage",
        LikeStatus::Liked,
    );
    let t8 = track(
        "demo_overdrive",
        "Analog Overdrive",
        &[("Riftline", "UC_DEMO_RIFTLINE")],
        "Clutch Sessions",
        206,
        "crimson_analog_overdrive",
        LikeStatus::Liked,
    );
    let t9 = track(
        "demo_amber",
        "Amber Telemetry",
        &[
            ("Nora Vance", "UC_DEMO_NORA_VANCE"),
            ("Soren Lind", "UC_DEMO_SOREN"),
        ],
        "Nordic Tape",
        228,
        "amber_telemetry",
        LikeStatus::Liked,
    );
    let t10 = track(
        "demo_starlight",
        "Starlight Boulevard",
        &[("Nora Vance", "UC_DEMO_NORA_VANCE")],
        "Midnight Signals",
        240,
        "violet_nora_starlight",
        LikeStatus::Liked,
    );

    let pl1 = playlist(
        "VLPL_FOCUS",
        "Deep Focus & Clutch",
        "Synthwave, chillstep & zero-distraction beats",
        "42 songs",
        "crimson_pl_focus",
        &[],
    );
    let pl2 = playlist(
        "VLPL_MIDNIGHT",
        "Obsidian Late Night",
        "Curated dark electronic & downtempo",
        "36 songs",
        "cobalt_pl_midnight",
        &[],
    );
    let pl3 = playlist(
        "VLPL_LOFI",
        "Analog Lo-Fi Studio",
        "Warm tape hiss & mellow keys",
        "58 songs",
        "emerald_pl_lofi",
        &[],
    );
    let pl4 = playlist(
        "VLPL_DRIVE",
        "Highway 2 AM",
        "Retrowave, dream pop & neon guitars",
        "29 songs",
        "amber_pl_drive",
        &[],
    );
    let pl5 = playlist(
        "VLPL_INDIE",
        "Nordic Indie Acoustic",
        "Crisp studio sessions from Stockholm & Oslo",
        "31 songs",
        "sage_pl_indie",
        &[],
    );
    let pl6 = playlist(
        "VLPL_JAPAN",
        "Tokyo City Pop Essentials",
        "80s grooves & modern Shibuya revival",
        "44 songs",
        "magenta_pl_tokyo",
        &[],
    );

    // Artist albums & singles for Nora Vance
    let alb1 = playlist(
        "MPREb_NORA_OBSIDIAN",
        "Obsidian Nights",
        "Album · 2025",
        "12 songs",
        "cobalt_midnight_horizon",
        &[("Nora Vance", "UC_DEMO_NORA_VANCE")],
    );
    let alb2 = playlist(
        "MPREb_NORA_SIGNALS",
        "Midnight Signals",
        "Album · 2024",
        "10 songs",
        "violet_nora_starlight",
        &[("Nora Vance", "UC_DEMO_NORA_VANCE")],
    );
    let alb3 = playlist(
        "MPREb_NORA_REFRACTION",
        "Refraction (Deluxe)",
        "Album · 2023",
        "14 songs",
        "emerald_glass_mirage",
        &[("Nora Vance", "UC_DEMO_NORA_VANCE")],
    );
    let alb4 = playlist(
        "MPREb_NORA_TAPE",
        "Nordic Tape Sessions",
        "Album · 2022",
        "9 songs",
        "amber_telemetry",
        &[("Nora Vance", "UC_DEMO_NORA_VANCE")],
    );

    let sng1 = playlist(
        "MPREb_NORA_S1",
        "Velvet Static (Single)",
        "Single · 2026",
        "2 songs",
        "magenta_velvet_static",
        &[("Nora Vance", "UC_DEMO_NORA_VANCE")],
    );
    let sng2 = playlist(
        "MPREb_NORA_S2",
        "Zero Latency EP",
        "EP · 2025",
        "4 songs",
        "cyan_kaito_ep",
        &[("Nora Vance", "UC_DEMO_NORA_VANCE")],
    );
    let sng3 = playlist(
        "MPREb_NORA_S3",
        "Afterglow Live at Berghain",
        "Single · 2025",
        "3 songs",
        "crimson_overdrive_live",
        &[("Nora Vance", "UC_DEMO_NORA_VANCE")],
    );
    let sng4 = playlist(
        "MPREb_NORA_S4",
        "Shibuya Frequency (Remix)",
        "Single · 2024",
        "2 songs",
        "emerald_shibuya_rain",
        &[("Nora Vance", "UC_DEMO_NORA_VANCE")],
    );

    let art_nora = artist_summary(
        "UC_DEMO_NORA_VANCE",
        "Nora Vance",
        "4.8M monthly listeners",
        "violet_nora_avatar",
    );
    let art_kaito = artist_summary(
        "UC_DEMO_KAITO",
        "Kaito",
        "2.1M monthly listeners",
        "cyan_kaito_avatar",
    );
    let art_mireille = artist_summary(
        "UC_DEMO_MIREILLE",
        "Mireille",
        "3.4M monthly listeners",
        "magenta_neon_avatar",
    );
    let art_haruka = artist_summary(
        "UC_DEMO_HARUKA",
        "Haruka Sato",
        "1.9M monthly listeners",
        "emerald_shibuya_avatar",
    );
    let art_kieran = artist_summary(
        "UC_DEMO_KIERAN",
        "Kieran & The Echoes",
        "1.2M monthly listeners",
        "amber_solaris_avatar",
    );
    let art_riftline = artist_summary(
        "UC_DEMO_RIFTLINE",
        "Riftline",
        "980K monthly listeners",
        "crimson_overdrive_avatar",
    );

    let nora_detail = ArtistDetail {
        browse_id: "UC_DEMO_NORA_VANCE".to_owned(),
        name: "Nora Vance".to_owned(),
        description: Some(
            "Stockholm-born electronic producer and vocalist blending analog modular synths, late-night shoegaze textures, and razor-crisp studio drums. Her albums Obsidian Nights and Midnight Signals became cult staples for deep-focus studio sessions and midnight drives across Europe and Tokyo."
                .to_owned(),
        ),
        subscribers: Some("1.84M subscribers · 4.8M monthly listeners".to_owned()),
        thumbnail_url: Some("demo://violet_nora_avatar".to_owned()),
        banner_url: Some("demo://violet_nora_banner".to_owned()),
        top_songs: vec![
            t10.clone(),
            t1.clone(),
            t7.clone(),
            t6.clone(),
            t9.clone(),
        ],
        top_songs_browse_id: Some("VLPL_NORA_TOP".to_owned()),
        albums: vec![alb1, alb2, alb3, alb4],
        singles: vec![sng1, sng2, sng3, sng4],
        related_artists: vec![
            art_kaito.clone(),
            art_mireille.clone(),
            art_haruka.clone(),
            art_kieran.clone(),
            art_riftline.clone(),
        ],
    };

    let mut artists_by_id = HashMap::new();
    artists_by_id.insert(nora_detail.browse_id.clone(), nora_detail.clone());

    // Build secondary demo artists so clicking related artists / other artists in demo mode works seamlessly!
    let secondary_artists = [
        (
            "UC_DEMO_KAITO",
            "Kaito",
            "Tokyo-based sound designer crafting glacial ambient techno and iridescent midnight synth arpeggios.",
            "920K subscribers · 2.1M monthly listeners",
            "demo://cyan_kaito_avatar",
            "demo://cyan_kaito_banner",
            vec![t1.clone(), t4.clone(), t5.clone()],
        ),
        (
            "UC_DEMO_MIREILLE",
            "Mireille",
            "Parisian dream-pop composer pairing lush vintage Juno pads with hypnotic French vocal harmonies.",
            "1.4M subscribers · 3.4M monthly listeners",
            "demo://magenta_neon_avatar",
            "demo://magenta_neon_banner",
            vec![t2.clone(), t6.clone(), t10.clone()],
        ),
        (
            "UC_DEMO_HARUKA",
            "Haruka Sato",
            "Modern Shibuya city-pop songwriter fusing crisp electric pianos, bass grooves, and rain-soaked Tokyo atmosphere.",
            "810K subscribers · 1.9M monthly listeners",
            "demo://emerald_shibuya_avatar",
            "demo://emerald_shibuya_banner",
            vec![t5.clone(), t7.clone(), t1.clone()],
        ),
        (
            "UC_DEMO_KIERAN",
            "Kieran & The Echoes",
            "Atmospheric post-rock and analog synth quartet known for sweeping golden-hour instrumentals.",
            "640K subscribers · 1.2M monthly listeners",
            "demo://amber_solaris_avatar",
            "demo://amber_solaris_banner",
            vec![t3.clone(), t9.clone(), t8.clone()],
        ),
        (
            "UC_DEMO_RIFTLINE",
            "Riftline",
            "High-energy darksynth and precision breakbeat producer engineered for late-night clutch focus.",
            "510K subscribers · 980K monthly listeners",
            "demo://crimson_overdrive_avatar",
            "demo://crimson_overdrive_banner",
            vec![t8.clone(), t2.clone(), t1.clone()],
        ),
    ];

    for (bid, name, bio, subs, thumb, banner, songs) in secondary_artists {
        artists_by_id.insert(
            bid.to_owned(),
            ArtistDetail {
                browse_id: bid.to_owned(),
                name: name.to_owned(),
                description: Some(bio.to_owned()),
                subscribers: Some(subs.to_owned()),
                thumbnail_url: Some(thumb.to_owned()),
                banner_url: Some(banner.to_owned()),
                top_songs: songs,
                top_songs_browse_id: Some(format!("VLPL_{bid}")),
                albums: vec![pl2.clone(), pl3.clone(), pl4.clone()],
                singles: vec![pl6.clone(), pl1.clone()],
                related_artists: vec![
                    art_nora.clone(),
                    art_kaito.clone(),
                    art_mireille.clone(),
                    art_haruka.clone(),
                ],
            },
        );
    }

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
        t5.clone(),
        t1.clone(),
        t2.clone(),
        t4.clone(),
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
        thumbnail_url: t5.thumbnail_url.clone(),
        tracks: liked_tracks,
        continuation: Some("demo_more_liked".to_owned()),
    };

    let playlists = vec![pl1.clone(), pl2.clone(), pl3.clone(), pl4, pl5, pl6];

    let search_results = SearchResults {
        top_result: None,
        top_artist: Some(art_nora.clone()),
        tracks: vec![t1.clone(), t10.clone(), t2.clone(), t5.clone(), t3.clone()],
        playlists: vec![pl1, pl2, pl3],
        artists: vec![
            art_nora,
            art_kaito,
            art_mireille,
            art_haruka,
            art_kieran,
            art_riftline,
        ],
    };

    let queue = vec![t1.clone(), t2, t3, t4, t5, t6, t7, t8];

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
            avatar_url: Some("demo://cobalt_avatar_alex".to_owned()),
        },
        home_feed,
        explore_feed,
        liked_songs,
        playlists,
        search_results,
        snapshot,
        lyrics,
        featured_artist: nora_detail,
        artists_by_id,
    }
}

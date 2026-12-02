use std::collections::HashSet;

use serde_json::{json, Map, Value};
use tracing::warn;
use ytm_core::{
    ArtistDetail, ArtistRef, ArtistSummary, HomeFeed, HomeItem, HomeSection, LikeStatus,
    PlaylistDetail, PlaylistSummary, Track, YtmError,
};

use crate::client::InnerClient;

/// Extracts concatenated plain text from an InnerTube text object (`simpleText` or `runs[].text`).
pub fn extract_text(val: &Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    if let Some(s) = val.get("simpleText").and_then(Value::as_str) {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    if let Some(runs) = val.get("runs").and_then(Value::as_array) {
        let mut out = String::new();
        for run in runs {
            if let Some(t) = run.get("text").and_then(Value::as_str) {
                out.push_str(t);
            }
        }
        let trimmed = out.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    None
}

/// Extracts the best-resolution thumbnail URL from any InnerTube thumbnail container,
/// preferring square album artwork with the highest resolution.
pub fn best_thumbnail(val: &Value) -> Option<String> {
    let arr = find_thumbnails_array(val)?;
    if arr.is_empty() {
        return None;
    }

    let mut best_square: Option<(u64, &str)> = None;
    let mut best_any: Option<(u64, &str)> = None;

    for thumb in arr {
        let Some(url) = thumb.get("url").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if url.is_empty() {
            continue;
        }
        let w = thumb.get("width").and_then(Value::as_u64).unwrap_or(0);
        let h = thumb.get("height").and_then(Value::as_u64).unwrap_or(0);
        let area = w.saturating_mul(h);

        let is_square = is_square_dims(w, h);

        if is_square && best_square.is_none_or(|(best_area, _)| area >= best_area) {
            best_square = Some((area, url));
        }
        if best_any.is_none_or(|(best_area, _)| area >= best_area) {
            best_any = Some((area, url));
        }
    }

    best_square
        .or(best_any)
        .map(|(_, url)| normalize_thumbnail_url(url))
}

/// Extracts the highest-resolution strictly square thumbnail URL, if any is present.
pub fn best_square_thumbnail(val: &Value) -> Option<String> {
    let arr = find_thumbnails_array(val)?;
    let mut best_square: Option<(u64, &str)> = None;

    for thumb in arr {
        let Some(url) = thumb.get("url").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if url.is_empty() {
            continue;
        }
        let w = thumb.get("width").and_then(Value::as_u64).unwrap_or(0);
        let h = thumb.get("height").and_then(Value::as_u64).unwrap_or(0);
        if !is_square_dims(w, h) {
            continue;
        }
        let area = w.saturating_mul(h);
        if best_square.is_none_or(|(best_area, _)| area >= best_area) {
            best_square = Some((area, url));
        }
    }

    best_square.map(|(_, url)| normalize_thumbnail_url(url))
}

/// Extracts the highest-resolution wide banner thumbnail URL, falling back to largest overall.
pub fn best_wide_thumbnail(val: &Value) -> Option<String> {
    let arr = find_thumbnails_array(val)?;
    if arr.is_empty() {
        return None;
    }

    let mut best_wide: Option<(u64, &str)> = None;
    let mut best_any: Option<(u64, &str)> = None;

    for thumb in arr {
        let Some(url) = thumb.get("url").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if url.is_empty() {
            continue;
        }
        let w = thumb.get("width").and_then(Value::as_u64).unwrap_or(0);
        let h = thumb.get("height").and_then(Value::as_u64).unwrap_or(0);
        let area = w.saturating_mul(h);

        if w > h && best_wide.is_none_or(|(best_area, _)| area >= best_area) {
            best_wide = Some((area, url));
        }
        if best_any.is_none_or(|(best_area, _)| area >= best_area) {
            best_any = Some((area, url));
        }
    }

    best_wide
        .or(best_any)
        .map(|(_, url)| normalize_thumbnail_url(url))
}

fn is_square_dims(w: u64, h: u64) -> bool {
    w > 0 && h > 0 && {
        let min_d = w.min(h);
        let max_d = w.max(h);
        min_d.saturating_mul(10) >= max_d.saturating_mul(9)
    }
}

fn find_thumbnails_array(val: &Value) -> Option<&Vec<Value>> {
    if let Some(arr) = val.as_array() {
        return Some(arr);
    }
    for ptr in [
        "/thumbnails",
        "/thumbnail/thumbnails",
        "/musicThumbnailRenderer/thumbnail/thumbnails",
        "/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails",
        "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails",
        "/croppedSquareThumbnailRenderer/thumbnail/thumbnails",
        "/background/musicThumbnailRenderer/thumbnail/thumbnails",
    ] {
        if let Some(arr) = val.pointer(ptr).and_then(Value::as_array) {
            return Some(arr);
        }
    }
    None
}

fn normalize_thumbnail_url(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        url.to_string()
    }
}

/// Parses `m:ss` or `h:mm:ss` duration labels into total seconds.
pub fn parse_duration_str(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return None;
    }
    let mut nums = Vec::with_capacity(parts.len());
    for part in &parts {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        nums.push(part.parse::<u64>().ok()?);
    }
    match nums.as_slice() {
        [mins, secs] if *secs < 60 => Some(mins.saturating_mul(60).saturating_add(*secs)),
        [hours, mins, secs] if *mins < 60 && *secs < 60 => Some(
            hours
                .saturating_mul(3600)
                .saturating_add(mins.saturating_mul(60))
                .saturating_add(*secs),
        ),
        _ => None,
    }
}

/// Converts an InnerTube rating string (`LIKE` / `DISLIKE` / `INDIFFERENT`) to [`LikeStatus`].
pub fn parse_like_status_str(s: &str) -> LikeStatus {
    match s.trim().to_ascii_uppercase().as_str() {
        "LIKE" => LikeStatus::Liked,
        "DISLIKE" => LikeStatus::Disliked,
        _ => LikeStatus::Indifferent,
    }
}

/// Best-effort extraction of `LikeStatus` from a track renderer's menu / buttons / overlays.
pub fn extract_like_status(item: &Value) -> LikeStatus {
    // 1. Direct `likeButtonRenderer.likeStatus` in top-level menu buttons or overlays.
    if let Some(buttons) = item
        .pointer("/menu/menuRenderer/topLevelButtons")
        .and_then(Value::as_array)
    {
        for btn in buttons {
            if let Some(status) = btn
                .pointer("/likeButtonRenderer/likeStatus")
                .and_then(Value::as_str)
            {
                return parse_like_status_str(status);
            }
        }
    }

    // 2. Menu items (`toggleMenuServiceItemRenderer` with `likeEndpoint`).
    if let Some(items) = item
        .pointer("/menu/menuRenderer/items")
        .and_then(Value::as_array)
    {
        for entry in items {
            let Some(toggle) = entry.get("toggleMenuServiceItemRenderer") else {
                continue;
            };
            let default_status = toggle
                .pointer("/defaultServiceEndpoint/likeEndpoint/status")
                .and_then(Value::as_str);
            let default_icon = toggle
                .pointer("/defaultIcon/iconType")
                .and_then(Value::as_str)
                .unwrap_or("");
            if default_status == Some("INDIFFERENT") {
                if default_icon.contains("DISLIKE") || default_icon.contains("THUMB_DOWN") {
                    return LikeStatus::Disliked;
                }
                if default_icon.contains("LIKE")
                    || default_icon.contains("THUMB_UP")
                    || default_icon.contains("FAVORITE")
                {
                    return LikeStatus::Liked;
                }
            }
        }
    }

    LikeStatus::Indifferent
}

pub fn page_type_of_nav(nav: &Value) -> Option<&str> {
    nav.pointer(
        "/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType",
    )
    .and_then(Value::as_str)
}

/// Extracts a non-empty `browseEndpoint.browseId` from a `navigationEndpoint` / `onTap` object.
pub fn browse_id_of_nav(nav: &Value) -> Option<&str> {
    nav.pointer("/browseEndpoint/browseId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Returns the artist channel browse ID (`UC...` or `MUSIC_PAGE_TYPE_ARTIST`) if `nav` targets an artist.
///
/// When `allow_user_channel` is true (e.g. track artist metadata runs), `MUSIC_PAGE_TYPE_USER_CHANNEL`
/// links with a `UC...` browse ID are also treated as artist links. When false (e.g. search items and
/// artist shelves), explicit user profiles (`MUSIC_PAGE_TYPE_USER_CHANNEL`) are excluded.
pub fn artist_browse_id_of_nav(nav: &Value, allow_user_channel: bool) -> Option<String> {
    let browse_id = browse_id_of_nav(nav)?;
    match page_type_of_nav(nav) {
        Some("MUSIC_PAGE_TYPE_ARTIST") => Some(browse_id.to_string()),
        Some("MUSIC_PAGE_TYPE_USER_CHANNEL") if allow_user_channel => Some(browse_id.to_string()),
        None if browse_id.starts_with("UC") => Some(browse_id.to_string()),
        _ => None,
    }
}

fn is_bullet_separator(s: &str) -> bool {
    matches!(s.trim(), "•" | "·")
}

fn is_separator_text(s: &str) -> bool {
    matches!(
        s.trim(),
        "" | "•" | "·" | "," | "&" | "-" | "—" | "|" | "/"
    )
}

fn is_non_artist_metadata_token(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || is_separator_text(t) {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "song"
            | "video"
            | "single"
            | "ep"
            | "album"
            | "playlist"
            | "artist"
            | "podcast"
            | "episode"
            | "profile"
            | "explicit"
            | "radio"
            | "mix"
    ) {
        return true;
    }
    if parse_duration_str(t).is_some() {
        return true;
    }
    if lower.ends_with("plays")
        || lower.ends_with("play")
        || lower.ends_with("views")
        || lower.ends_with("view")
        || lower.ends_with("songs")
        || lower.ends_with("song")
        || lower.ends_with("tracks")
        || lower.ends_with("subscribers")
        || lower.ends_with("monthly audience")
        || lower.ends_with("listeners")
    {
        return true;
    }
    if t.len() == 4 && t.bytes().all(|b| b.is_ascii_digit()) {
        // Likely a release year like "2024".
        return true;
    }
    false
}

/// Parsed track metadata extracted from a slice of InnerTube `runs`.
#[derive(Debug, Default)]
pub struct ParsedMetadata {
    pub artists: Vec<String>,
    pub artist_refs: Vec<ArtistRef>,
    pub album: Option<String>,
    pub duration_secs: Option<u64>,
}

/// Pushes an [`ArtistRef`] into `list`, deduplicating by name while upgrading `browse_id` if found.
pub fn push_unique_artist_ref(list: &mut Vec<ArtistRef>, name: &str, browse_id: Option<String>) {
    if let Some(existing) = list.iter_mut().find(|r| r.name == name) {
        if existing.browse_id.is_none() && browse_id.is_some() {
            existing.browse_id = browse_id;
        }
        return;
    }
    list.push(ArtistRef {
        name: name.to_string(),
        browse_id,
    });
}

#[derive(Debug, Default)]
struct ParsedColumnRuns {
    typed_refs: Vec<ArtistRef>,
    untyped_refs: Vec<ArtistRef>,
    album: Option<String>,
    duration_secs: Option<u64>,
}

fn parse_column_runs(runs: &[Value]) -> ParsedColumnRuns {
    #[derive(Default)]
    struct Segment {
        entries: Vec<ArtistRef>,
        has_typed_artist: bool,
    }

    let mut segments: Vec<Segment> = vec![Segment::default()];
    let mut album = None;
    let mut duration_secs = None;

    for run in runs {
        let Some(text) = run.get("text").and_then(Value::as_str) else {
            continue;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        if is_bullet_separator(trimmed) {
            segments.push(Segment::default());
            continue;
        }
        if is_separator_text(trimmed) {
            continue;
        }
        if let Some(dur) = parse_duration_str(trimmed) {
            duration_secs = Some(dur);
            continue;
        }

        let seg = segments.last_mut().expect("at least one segment");
        if let Some(nav) = run.get("navigationEndpoint") {
            if let Some(bid) = artist_browse_id_of_nav(nav, true) {
                seg.has_typed_artist = true;
                push_unique_artist_ref(&mut seg.entries, trimmed, Some(bid));
                continue;
            }
            if page_type_of_nav(nav) == Some("MUSIC_PAGE_TYPE_ALBUM") {
                if album.is_none() {
                    album = Some(trimmed.to_string());
                }
                continue;
            }
            if browse_id_of_nav(nav).is_some() {
                // Non-artist browse link (e.g. playlist / podcast); don't treat as an artist.
                continue;
            }
        }

        if !is_non_artist_metadata_token(trimmed) {
            push_unique_artist_ref(&mut seg.entries, trimmed, None);
        }
    }

    let mut typed_refs = Vec::new();
    let mut untyped_refs = Vec::new();
    for seg in segments {
        if seg.has_typed_artist {
            for r in seg.entries {
                push_unique_artist_ref(&mut typed_refs, &r.name, r.browse_id);
            }
        } else {
            for r in seg.entries {
                push_unique_artist_ref(&mut untyped_refs, &r.name, r.browse_id);
            }
        }
    }

    ParsedColumnRuns {
        typed_refs,
        untyped_refs,
        album,
        duration_secs,
    }
}

/// Extracts artist names, clickable [`ArtistRef`]s, album name, and duration from InnerTube `runs`.
pub fn parse_metadata_runs_with_refs(runs: &[Value]) -> ParsedMetadata {
    let parsed = parse_column_runs(runs);
    let artist_refs = if !parsed.typed_refs.is_empty() {
        parsed.typed_refs
    } else {
        parsed.untyped_refs
    };
    let artists = artist_refs.iter().map(|r| r.name.clone()).collect();
    ParsedMetadata {
        artists,
        artist_refs,
        album: parsed.album,
        duration_secs: parsed.duration_secs,
    }
}

/// Extracts only explicitly artist-linked references (plus co-artists in the same bullet segment)
/// from InnerTube `runs` — suitable for album/playlist subtitles without capturing publisher labels.
pub fn extract_typed_artist_refs(runs: &[Value]) -> Vec<ArtistRef> {
    parse_column_runs(runs).typed_refs
}

/// Extracts `(artists, album, duration_secs)` from a slice of InnerTube `runs`.
pub fn parse_metadata_runs(runs: &[Value]) -> (Vec<String>, Option<String>, Option<u64>) {
    let parsed = parse_metadata_runs_with_refs(runs);
    (parsed.artists, parsed.album, parsed.duration_secs)
}

pub fn extract_track_count_from_subtitle(subtitle: &str) -> Option<String> {
    for part in subtitle.split(['•', '·']) {
        let t = part.trim();
        let lower = t.to_ascii_lowercase();
        if (lower.contains("song") || lower.contains("track") || lower.contains("video"))
            && t.chars().any(|c| c.is_ascii_digit())
        {
            return Some(t.to_string());
        }
    }
    None
}

pub fn derive_playlist_id(browse_id: &str, explicit_playlist_id: Option<&str>) -> String {
    if let Some(pid) = explicit_playlist_id {
        let trimmed = pid.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    browse_id
        .strip_prefix("VL")
        .unwrap_or(browse_id)
        .to_string()
}

pub fn normalize_playlist_browse_id(browse_id: &str) -> String {
    let trimmed = browse_id.trim();
    if trimmed.starts_with("VL")
        || trimmed.starts_with("MPREb_")
        || trimmed.starts_with("FE")
        || trimmed.starts_with("UC")
        || trimmed.starts_with("MPLYt")
    {
        trimmed.to_string()
    } else {
        format!("VL{trimmed}")
    }
}

/// Parses a `musicTwoRowItemRenderer` into a [`HomeItem`] (`Track` or `Playlist`).
pub fn parse_two_row_item(renderer: &Value) -> Option<HomeItem> {
    let title = extract_text(renderer.get("title")?)?;
    let subtitle = renderer
        .get("subtitle")
        .and_then(extract_text)
        .unwrap_or_default();
    let thumbnail_url = renderer
        .get("thumbnailRenderer")
        .and_then(best_thumbnail)
        .or_else(|| renderer.get("thumbnail").and_then(best_thumbnail));

    let nav = renderer.get("navigationEndpoint");
    let overlay_play_nav = renderer.pointer(
        "/thumbnailOverlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint",
    );

    // Track if navigationEndpoint has a watchEndpoint.videoId (or no browseEndpoint and overlay has watchEndpoint.videoId).
    let watch_endpoint = nav
        .and_then(|n| n.get("watchEndpoint"))
        .or_else(|| {
            if nav.and_then(|n| n.get("browseEndpoint")).is_none() {
                overlay_play_nav.and_then(|n| n.get("watchEndpoint"))
            } else {
                None
            }
        });

    if let Some(watch) = watch_endpoint {
        if let Some(video_id) = watch
            .get("videoId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            let runs = renderer
                .pointer("/subtitle/runs")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let meta = parse_metadata_runs_with_refs(runs);
            let playlist_id = watch
                .get("playlistId")
                .and_then(Value::as_str)
                .map(str::to_string);

            return Some(HomeItem::Track(Track {
                video_id: video_id.to_string(),
                title,
                artists: meta.artists,
                artist_refs: meta.artist_refs,
                album: meta.album,
                duration_secs: meta.duration_secs,
                thumbnail_url,
                like_status: extract_like_status(renderer),
                playlist_id,
                set_video_id: None,
            }));
        }
    }

    // Playlist / Album / Channel item via browseEndpoint.
    let browse_id = nav
        .and_then(|n| n.pointer("/browseEndpoint/browseId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;

    let explicit_pid = overlay_play_nav
        .and_then(|n| {
            n.pointer("/watchPlaylistEndpoint/playlistId")
                .or_else(|| n.pointer("/watchEndpoint/playlistId"))
        })
        .and_then(Value::as_str);

    let playlist_id = derive_playlist_id(browse_id, explicit_pid);
    let track_count = extract_track_count_from_subtitle(&subtitle);
    let subtitle_runs = renderer
        .pointer("/subtitle/runs")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let artist_refs = extract_typed_artist_refs(subtitle_runs);

    Some(HomeItem::Playlist(PlaylistSummary {
        browse_id: browse_id.to_string(),
        playlist_id,
        title,
        subtitle,
        track_count,
        thumbnail_url,
        artist_refs,
    }))
}

/// Parses a `musicTwoRowItemRenderer` into an [`ArtistSummary`] when it targets an artist page.
pub fn parse_two_row_artist(renderer: &Value) -> Option<ArtistSummary> {
    let nav = renderer
        .get("navigationEndpoint")
        .or_else(|| renderer.pointer("/title/runs/0/navigationEndpoint"))?;
    let browse_id = artist_browse_id_of_nav(nav, false)?;
    let name = extract_text(renderer.get("title")?)?;
    let subtitle = renderer
        .get("subtitle")
        .and_then(extract_text)
        .unwrap_or_default();
    let thumbnail_url = renderer
        .get("thumbnailRenderer")
        .and_then(best_thumbnail)
        .or_else(|| renderer.get("thumbnail").and_then(best_thumbnail));

    Some(ArtistSummary {
        browse_id,
        name,
        subtitle,
        thumbnail_url,
    })
}

/// Parses a `musicResponsiveListItemRenderer` into an [`ArtistSummary`] when it targets an artist page.
pub fn parse_responsive_list_item_artist(renderer: &Value) -> Option<ArtistSummary> {
    let flex_cols = renderer.get("flexColumns").and_then(Value::as_array)?;
    let title_col = flex_cols
        .first()
        .and_then(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text"));
    let name = title_col.and_then(extract_text)?;

    // Do not misclassify playable tracks as artists.
    let has_video_id = renderer
        .pointer("/playlistItemData/videoId")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
        || renderer
            .pointer("/navigationEndpoint/watchEndpoint/videoId")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
    if has_video_id {
        return None;
    }

    let nav = renderer.get("navigationEndpoint").or_else(|| {
        title_col
            .and_then(|t| t.get("runs"))
            .and_then(Value::as_array)
            .and_then(|runs| runs.iter().find_map(|r| r.get("navigationEndpoint")))
    })?;
    let browse_id = artist_browse_id_of_nav(nav, false)?;

    let subtitle = flex_cols
        .get(1)
        .and_then(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text"))
        .and_then(extract_text)
        .unwrap_or_default();
    let thumbnail_url = renderer
        .get("thumbnail")
        .and_then(best_thumbnail)
        .or_else(|| renderer.get("thumbnailRenderer").and_then(best_thumbnail));

    Some(ArtistSummary {
        browse_id,
        name,
        subtitle,
        thumbnail_url,
    })
}

/// Parses a `musicResponsiveListItemRenderer` into a [`HomeItem`] (`Track` or `Playlist`).
pub fn parse_responsive_list_item(
    renderer: &Value,
    default_playlist_id: Option<&str>,
) -> Option<HomeItem> {
    let flex_cols = renderer.get("flexColumns").and_then(Value::as_array)?;
    let title_col = flex_cols
        .first()
        .and_then(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text"));
    let title = title_col.and_then(extract_text)?;

    let thumbnail_url = renderer
        .get("thumbnail")
        .and_then(best_thumbnail)
        .or_else(|| renderer.get("thumbnailRenderer").and_then(best_thumbnail));

    let overlay_play = renderer.pointer(
        "/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint",
    );

    // Attempt to locate a playable `videoId` across all standard InnerTube placements.
    let title_watch = title_col
        .and_then(|t| t.get("runs"))
        .and_then(Value::as_array)
        .and_then(|runs| {
            runs.iter()
                .find_map(|r| r.pointer("/navigationEndpoint/watchEndpoint"))
        });

    let video_id = renderer
        .pointer("/playlistItemData/videoId")
        .and_then(Value::as_str)
        .or_else(|| {
            overlay_play
                .and_then(|n| n.pointer("/watchEndpoint/videoId"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            title_watch
                .and_then(|w| w.get("videoId"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            renderer
                .pointer("/navigationEndpoint/watchEndpoint/videoId")
                .and_then(Value::as_str)
        })
        .filter(|s| !s.is_empty());

    if let Some(vid) = video_id {
        let mut artist_refs: Vec<ArtistRef> = Vec::new();
        let mut fallback_artist_refs: Vec<ArtistRef> = Vec::new();
        let mut album = None;
        let mut duration_secs = None;

        // Check fixed columns first (usually duration).
        if let Some(fixed_cols) = renderer.get("fixedColumns").and_then(Value::as_array) {
            for col in fixed_cols {
                if let Some(txt) = col
                    .pointer("/musicResponsiveListItemFixedColumnRenderer/text")
                    .and_then(extract_text)
                {
                    if let Some(dur) = parse_duration_str(&txt) {
                        duration_secs = Some(dur);
                    }
                }
            }
        }

        // Inspect secondary flex columns for artists, album, and duration.
        for (idx, col) in flex_cols.iter().enumerate().skip(1) {
            let Some(runs) = col
                .pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs")
                .and_then(Value::as_array)
            else {
                continue;
            };

            let parsed = parse_column_runs(runs);
            if let Some(dur) = parsed.duration_secs {
                duration_secs = Some(dur);
            }
            if album.is_none() && parsed.album.is_some() {
                album = parsed.album;
            }
            for a in parsed.typed_refs {
                push_unique_artist_ref(&mut artist_refs, &a.name, a.browse_id);
            }
            if idx == 1 {
                for a in parsed.untyped_refs {
                    push_unique_artist_ref(&mut fallback_artist_refs, &a.name, a.browse_id);
                }
            } else if idx >= 2 && album.is_none() && !parsed.untyped_refs.is_empty() {
                album = Some(parsed.untyped_refs[0].name.clone());
            }
        }

        if artist_refs.is_empty() {
            artist_refs = fallback_artist_refs;
        }
        let artists = artist_refs.iter().map(|r| r.name.clone()).collect();

        let playlist_id = overlay_play
            .and_then(|n| n.pointer("/watchEndpoint/playlistId"))
            .and_then(Value::as_str)
            .or_else(|| {
                title_watch
                    .and_then(|w| w.get("playlistId"))
                    .and_then(Value::as_str)
            })
            .or(default_playlist_id)
            .map(str::to_string);

        let set_video_id = renderer
            .pointer("/playlistItemData/playlistSetVideoId")
            .and_then(Value::as_str)
            .map(str::to_string);

        return Some(HomeItem::Track(Track {
            video_id: vid.to_string(),
            title,
            artists,
            artist_refs,
            album,
            duration_secs,
            thumbnail_url,
            like_status: extract_like_status(renderer),
            playlist_id,
            set_video_id,
        }));
    }

    // Otherwise check if this list item is a playlist, album, or artist entry.
    let browse_id = renderer
        .pointer("/navigationEndpoint/browseEndpoint/browseId")
        .and_then(Value::as_str)
        .or_else(|| {
            title_col
                .and_then(|t| t.get("runs"))
                .and_then(Value::as_array)
                .and_then(|runs| {
                    runs.iter().find_map(|r| {
                        r.pointer("/navigationEndpoint/browseEndpoint/browseId")
                            .and_then(Value::as_str)
                    })
                })
        })
        .filter(|s| !s.is_empty())?;

    let subtitle = flex_cols
        .get(1)
        .and_then(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text"))
        .and_then(extract_text)
        .unwrap_or_default();

    let mut artist_refs = Vec::new();
    for col in flex_cols.iter().skip(1) {
        if let Some(runs) = col
            .pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs")
            .and_then(Value::as_array)
        {
            for r in extract_typed_artist_refs(runs) {
                push_unique_artist_ref(&mut artist_refs, &r.name, r.browse_id);
            }
        }
    }

    let explicit_pid = overlay_play
        .and_then(|n| {
            n.pointer("/watchPlaylistEndpoint/playlistId")
                .or_else(|| n.pointer("/watchEndpoint/playlistId"))
        })
        .and_then(Value::as_str);

    let playlist_id = derive_playlist_id(browse_id, explicit_pid);
    let track_count = extract_track_count_from_subtitle(&subtitle);

    Some(HomeItem::Playlist(PlaylistSummary {
        browse_id: browse_id.to_string(),
        playlist_id,
        title,
        subtitle,
        track_count,
        thumbnail_url,
        artist_refs,
    }))
}

/// Extracts a continuation token from a shelf/section object or its items list.
pub fn extract_continuation_token(container: &Value, items: Option<&[Value]>) -> Option<String> {
    // Pattern A: `continuations[0].nextContinuationData.continuation`
    if let Some(conts) = container.get("continuations").and_then(Value::as_array) {
        for c in conts {
            if let Some(tok) = c
                .pointer("/nextContinuationData/continuation")
                .or_else(|| c.pointer("/reloadContinuationData/continuation"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return Some(tok.to_string());
            }
        }
    }

    // Pattern B: `continuationItemRenderer.continuationEndpoint.continuationCommand.token`
    if let Some(list) = items {
        for item in list {
            if let Some(tok) = item
                .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return Some(tok.to_string());
            }
        }
    }

    None
}

/// Parses a Home or Explore browse JSON payload into [`HomeFeed`].
pub fn parse_home_feed_response(val: &Value) -> HomeFeed {
    let mut sections = Vec::new();
    let mut continuation = None;

    // Initial browse response (`singleColumnBrowseResultsRenderer` or `twoColumnBrowseResultsRenderer`)
    let section_list = val
        .pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer")
        .or_else(|| {
            val.pointer("/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer")
        })
        .or_else(|| val.pointer("/continuationContents/sectionListContinuation"));

    if let Some(sl) = section_list {
        let contents = sl
            .get("contents")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        continuation = extract_continuation_token(sl, Some(contents));
        for entry in contents {
            if let Some(sec) = parse_home_section(entry) {
                sections.push(sec);
            }
        }
    }

    // Also handle `onResponseReceivedActions[].appendContinuationItemsAction` continuations
    if let Some(actions) = val
        .get("onResponseReceivedActions")
        .and_then(Value::as_array)
    {
        for action in actions {
            if let Some(items) = action
                .pointer("/appendContinuationItemsAction/continuationItems")
                .and_then(Value::as_array)
            {
                if continuation.is_none() {
                    continuation = extract_continuation_token(action, Some(items));
                }
                for entry in items {
                    if let Some(sec) = parse_home_section(entry) {
                        sections.push(sec);
                    }
                }
            }
        }
    }

    HomeFeed {
        sections,
        continuation,
    }
}

fn parse_home_section(entry: &Value) -> Option<HomeSection> {
    if let Some(carousel) = entry.get("musicCarouselShelfRenderer") {
        let title = carousel
            .pointer("/header/musicCarouselShelfBasicHeaderRenderer/title")
            .or_else(|| carousel.pointer("/header/musicShelfBasicHeaderRenderer/title"))
            .and_then(extract_text)
            .unwrap_or_else(|| "Recommended".to_string());

        let mut items = Vec::new();
        if let Some(contents) = carousel.get("contents").and_then(Value::as_array) {
            for raw in contents {
                if let Some(item) = parse_shelf_item(raw) {
                    items.push(item);
                }
            }
        }
        return (!items.is_empty()).then_some(HomeSection { title, items });
    }

    if let Some(shelf) = entry.get("musicShelfRenderer") {
        let title = shelf
            .get("title")
            .and_then(extract_text)
            .unwrap_or_else(|| "Featured".to_string());
        let mut items = Vec::new();
        if let Some(contents) = shelf.get("contents").and_then(Value::as_array) {
            for raw in contents {
                if let Some(item) = parse_shelf_item(raw) {
                    items.push(item);
                }
            }
        }
        return (!items.is_empty()).then_some(HomeSection { title, items });
    }

    if let Some(grid) = entry.get("gridRenderer") {
        let title = grid
            .pointer("/header/gridHeaderRenderer/title")
            .and_then(extract_text)
            .unwrap_or_else(|| "Discover".to_string());
        let mut items = Vec::new();
        if let Some(raw_items) = grid.get("items").and_then(Value::as_array) {
            for raw in raw_items {
                if let Some(item) = parse_shelf_item(raw) {
                    items.push(item);
                }
            }
        }
        return (!items.is_empty()).then_some(HomeSection { title, items });
    }

    None
}

fn parse_shelf_item(raw: &Value) -> Option<HomeItem> {
    if let Some(two_row) = raw.get("musicTwoRowItemRenderer") {
        return parse_two_row_item(two_row);
    }
    if let Some(list_item) = raw.get("musicResponsiveListItemRenderer") {
        return parse_responsive_list_item(list_item, None);
    }
    None
}

/// Parses `FEmusic_liked_playlists` response, skipping the "New playlist" creation tile.
pub fn parse_library_playlists_response(val: &Value) -> Vec<PlaylistSummary> {
    let mut playlists = Vec::new();
    let mut seen = HashSet::new();

    let section_contents = val
        .pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .or_else(|| {
            val.pointer("/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        })
        .and_then(Value::as_array);

    let Some(sections) = section_contents else {
        return playlists;
    };

    for section in sections {
        if let Some(grid_items) = section
            .pointer("/gridRenderer/items")
            .and_then(Value::as_array)
        {
            for item in grid_items {
                if let Some(two_row) = item.get("musicTwoRowItemRenderer") {
                    if is_new_playlist_tile(two_row) {
                        continue;
                    }
                    if let Some(HomeItem::Playlist(pl)) = parse_two_row_item(two_row) {
                        if seen.insert(pl.browse_id.clone()) {
                            playlists.push(pl);
                        }
                    }
                }
            }
        }

        if let Some(shelf_items) = section
            .pointer("/musicShelfRenderer/contents")
            .and_then(Value::as_array)
        {
            for item in shelf_items {
                if let Some(list_item) = item.get("musicResponsiveListItemRenderer") {
                    if let Some(HomeItem::Playlist(pl)) = parse_responsive_list_item(list_item, None)
                    {
                        if seen.insert(pl.browse_id.clone()) {
                            playlists.push(pl);
                        }
                    }
                }
            }
        }
    }

    playlists
}

fn is_new_playlist_tile(two_row: &Value) -> bool {
    let browse_id = two_row
        .pointer("/navigationEndpoint/browseEndpoint/browseId")
        .and_then(Value::as_str);
    if browse_id.is_none_or(str::is_empty) {
        return true;
    }
    if two_row
        .pointer("/navigationEndpoint/createPlaylistEndpoint")
        .is_some()
        || two_row
            .pointer("/navigationEndpoint/playlistEditEndpoint")
            .is_some()
    {
        return true;
    }
    false
}

/// Parses a Playlist / Album / Liked Songs initial or continuation response into [`PlaylistDetail`].
pub fn parse_playlist_detail_response(
    browse_id: &str,
    val: &Value,
    is_continuation: bool,
) -> PlaylistDetail {
    let default_pid = derive_playlist_id(browse_id, None);
    let is_album = browse_id.starts_with("MPREb_");

    let mut title = String::new();
    let mut subtitle = String::new();
    let mut description = None;
    let mut thumbnail_url = None;
    let mut header_artist_refs: Vec<ArtistRef> = Vec::new();
    let mut tracks = Vec::new();
    let mut continuation = None;

    if !is_continuation {
        if let Some(header) = find_playlist_header(val) {
            title = header
                .get("title")
                .and_then(extract_text)
                .unwrap_or_default();

            let sub1 = header.get("subtitle").and_then(extract_text);
            let sub2 = header.get("secondSubtitle").and_then(extract_text);
            subtitle = match (sub1, sub2) {
                (Some(a), Some(b)) => format!("{a} • {b}"),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => String::new(),
            };

            // Capture header artists for albums (individual album tracks often omit artist column).
            if let Some(runs) = header
                .pointer("/straplineTextOne/runs")
                .or_else(|| header.pointer("/subtitle/runs"))
                .and_then(Value::as_array)
            {
                let meta = parse_metadata_runs_with_refs(runs);
                header_artist_refs = meta.artist_refs;
            }

            description = header
                .pointer("/description/musicDescriptionShelfRenderer/description")
                .or_else(|| header.get("description"))
                .and_then(extract_text);

            thumbnail_url = header
                .get("thumbnail")
                .and_then(best_thumbnail)
                .or_else(|| header.get("croppedSquareThumbnailRenderer").and_then(best_thumbnail));
        }

        // Primary track shelf location: two-column secondaryContents, fallback singleColumn.
        let secondary_section = val
            .pointer("/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer")
            .or_else(|| {
                val.pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer")
            });

        if let Some(sec_list) = secondary_section {
            let sec_contents = sec_list
                .get("contents")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);

            for sec in sec_contents {
                let shelf = sec
                    .get("musicPlaylistShelfRenderer")
                    .or_else(|| sec.get("musicShelfRenderer"));
                if let Some(shelf_val) = shelf {
                    let shelf_items = shelf_val
                        .get("contents")
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);

                    for raw in shelf_items {
                        if let Some(list_item) = raw.get("musicResponsiveListItemRenderer") {
                            if let Some(HomeItem::Track(t)) =
                                parse_responsive_list_item(list_item, Some(&default_pid))
                            {
                                tracks.push(t);
                            }
                        }
                    }

                    if continuation.is_none() {
                        continuation = extract_continuation_token(shelf_val, Some(shelf_items));
                    }
                }
            }

            if continuation.is_none() {
                continuation = extract_continuation_token(sec_list, Some(sec_contents));
            }
        }
    } else {
        // Style 1: `continuationContents.musicPlaylistShelfContinuation` / `musicShelfContinuation`
        let shelf_cont = val
            .pointer("/continuationContents/musicPlaylistShelfContinuation")
            .or_else(|| val.pointer("/continuationContents/musicShelfContinuation"));

        if let Some(cont) = shelf_cont {
            let items = cont
                .get("contents")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            for raw in items {
                if let Some(list_item) = raw.get("musicResponsiveListItemRenderer") {
                    if let Some(HomeItem::Track(t)) =
                        parse_responsive_list_item(list_item, Some(&default_pid))
                    {
                        tracks.push(t);
                    }
                }
            }
            continuation = extract_continuation_token(cont, Some(items));
        }

        // Style 2: `continuationContents.sectionListContinuation`
        if tracks.is_empty() {
            if let Some(sl) = val.pointer("/continuationContents/sectionListContinuation") {
                let sec_contents = sl
                    .get("contents")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                for sec in sec_contents {
                    if let Some(shelf_val) = sec
                        .get("musicPlaylistShelfRenderer")
                        .or_else(|| sec.get("musicShelfRenderer"))
                    {
                        let items = shelf_val
                            .get("contents")
                            .and_then(Value::as_array)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        for raw in items {
                            if let Some(list_item) = raw.get("musicResponsiveListItemRenderer") {
                                if let Some(HomeItem::Track(t)) =
                                    parse_responsive_list_item(list_item, Some(&default_pid))
                                {
                                    tracks.push(t);
                                }
                            }
                        }
                        if continuation.is_none() {
                            continuation = extract_continuation_token(shelf_val, Some(items));
                        }
                    }
                }
                if continuation.is_none() {
                    continuation = extract_continuation_token(sl, Some(sec_contents));
                }
            }
        }

        // Style 3: `onResponseReceivedActions[].appendContinuationItemsAction.continuationItems[]`
        if let Some(actions) = val
            .get("onResponseReceivedActions")
            .and_then(Value::as_array)
        {
            for action in actions {
                if let Some(items) = action
                    .pointer("/appendContinuationItemsAction/continuationItems")
                    .and_then(Value::as_array)
                {
                    for raw in items {
                        if let Some(list_item) = raw.get("musicResponsiveListItemRenderer") {
                            if let Some(HomeItem::Track(t)) =
                                parse_responsive_list_item(list_item, Some(&default_pid))
                            {
                                tracks.push(t);
                            }
                        }
                    }
                    if continuation.is_none() {
                        continuation = extract_continuation_token(action, Some(items));
                    }
                }
            }
        }
    }

    // Backfill album metadata onto tracks when viewing an album page (`MPREb_...`).
    if is_album {
        let header_artists: Vec<String> =
            header_artist_refs.iter().map(|r| r.name.clone()).collect();
        for track in &mut tracks {
            if track.album.is_none() && !title.is_empty() {
                track.album = Some(title.clone());
            }
            if track.thumbnail_url.is_none() {
                track.thumbnail_url = thumbnail_url.clone();
            }
            if track.artists.is_empty() && !header_artists.is_empty() {
                track.artists = header_artists.clone();
            }
            if track.artist_refs.is_empty() && !header_artist_refs.is_empty() {
                track.artist_refs = header_artist_refs.clone();
            } else if !header_artist_refs.is_empty() {
                for tr in &mut track.artist_refs {
                    if tr.browse_id.is_none() {
                        if let Some(matched) = header_artist_refs.iter().find(|hr| {
                            hr.browse_id.is_some() && hr.name.eq_ignore_ascii_case(&tr.name)
                        }) {
                            tr.browse_id = matched.browse_id.clone();
                        }
                    }
                }
            }
        }
    }

    PlaylistDetail {
        browse_id: browse_id.to_string(),
        title,
        subtitle,
        description,
        thumbnail_url,
        tracks,
        continuation,
    }
}

fn find_playlist_header(val: &Value) -> Option<&Value> {
    for ptr in [
        "/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents/0/musicResponsiveHeaderRenderer",
        "/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents/0/musicEditablePlaylistDetailHeaderRenderer/header/musicResponsiveHeaderRenderer",
        "/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents/0/musicEditablePlaylistDetailHeaderRenderer/header/musicDetailHeaderRenderer",
        "/header/musicDetailHeaderRenderer",
        "/header/musicResponsiveHeaderRenderer",
        "/header/musicEditablePlaylistDetailHeaderRenderer/header/musicDetailHeaderRenderer",
        "/header/musicEditablePlaylistDetailHeaderRenderer/header/musicResponsiveHeaderRenderer",
        "/header/musicVisualHeaderRenderer",
    ] {
        if let Some(h) = val.pointer(ptr) {
            return Some(h);
        }
    }
    None
}

pub async fn get_home(
    client: &InnerClient,
    continuation: Option<&str>,
) -> Result<HomeFeed, YtmError> {
    let mut body = Map::new();
    if let Some(tok) = continuation.filter(|s| !s.is_empty()) {
        body.insert("continuation".into(), json!(tok));
    } else {
        body.insert("browseId".into(), json!("FEmusic_home"));
    }
    let val = client.web_remix_post("browse", body, false).await?;
    Ok(parse_home_feed_response(&val))
}

pub async fn get_explore(client: &InnerClient) -> Result<HomeFeed, YtmError> {
    let mut body = Map::new();
    body.insert("browseId".into(), json!("FEmusic_explore"));
    let val = client.web_remix_post("browse", body, false).await?;
    Ok(parse_home_feed_response(&val))
}

pub async fn get_liked_songs(
    client: &InnerClient,
    continuation: Option<&str>,
) -> Result<PlaylistDetail, YtmError> {
    if client.session.read().await.is_none() {
        return Err(YtmError::AuthRequired(
            "sign in to access Liked Songs".into(),
        ));
    }

    let primary = get_playlist_inner(client, "VLLM", continuation, true).await;
    let mut detail = match primary {
        Ok(d) if !d.tracks.is_empty() || continuation.is_some() => d,
        Ok(_) => {
            warn!("VLLM returned no tracks; falling back to FEmusic_liked_videos");
            get_playlist_inner(client, "FEmusic_liked_videos", None, true).await?
        }
        Err(YtmError::AuthRequired(msg)) => return Err(YtmError::AuthRequired(msg)),
        Err(err) if continuation.is_none() => {
            warn!(error = %err, "VLLM browse failed; falling back to FEmusic_liked_videos");
            get_playlist_inner(client, "FEmusic_liked_videos", None, true).await?
        }
        Err(err) => return Err(err),
    };

    for track in &mut detail.tracks {
        if track.like_status == LikeStatus::Indifferent {
            track.like_status = LikeStatus::Liked;
        }
    }
    if detail.title.is_empty() && continuation.is_none() {
        detail.title = "Liked Songs".to_string();
    }

    Ok(detail)
}

pub async fn get_library_playlists(client: &InnerClient) -> Result<Vec<PlaylistSummary>, YtmError> {
    if client.session.read().await.is_none() {
        return Err(YtmError::AuthRequired(
            "sign in to access Library Playlists".into(),
        ));
    }
    let mut body = Map::new();
    body.insert("browseId".into(), json!("FEmusic_liked_playlists"));
    let val = client.web_remix_post("browse", body, true).await?;
    Ok(parse_library_playlists_response(&val))
}

pub async fn get_playlist(
    client: &InnerClient,
    browse_id: &str,
    continuation: Option<&str>,
) -> Result<PlaylistDetail, YtmError> {
    get_playlist_inner(client, browse_id, continuation, false).await
}

async fn get_playlist_inner(
    client: &InnerClient,
    browse_id: &str,
    continuation: Option<&str>,
    require_auth: bool,
) -> Result<PlaylistDetail, YtmError> {
    let normalized = normalize_playlist_browse_id(browse_id);
    let mut body = Map::new();
    let is_cont = if let Some(tok) = continuation.filter(|s| !s.is_empty()) {
        body.insert("continuation".into(), json!(tok));
        true
    } else {
        body.insert("browseId".into(), json!(normalized));
        false
    };

    let val = client.web_remix_post("browse", body, require_auth).await?;
    Ok(parse_playlist_detail_response(&normalized, &val, is_cont))
}

/// Fetches and parses a full YouTube Music Artist page (`UC...` browse ID).
pub async fn get_artist(client: &InnerClient, browse_id: &str) -> Result<ArtistDetail, YtmError> {
    let trimmed = browse_id.trim();
    if trimmed.is_empty() {
        return Err(YtmError::Api("artist browse_id is empty".into()));
    }

    let mut body = Map::new();
    body.insert("browseId".into(), json!(trimmed));
    let val = client.web_remix_post("browse", body, false).await?;
    let detail = parse_artist_detail_response(trimmed, &val);

    if detail.name.is_empty()
        && detail.top_songs.is_empty()
        && detail.albums.is_empty()
        && detail.singles.is_empty()
        && detail.related_artists.is_empty()
    {
        return Err(YtmError::Parse(format!(
            "artist browse '{trimmed}' returned no recognizable artist content"
        )));
    }

    Ok(detail)
}

/// Parses an InnerTube `/browse` payload for an Artist page (`UC...`) into [`ArtistDetail`].
pub fn parse_artist_detail_response(browse_id: &str, val: &Value) -> ArtistDetail {
    let mut name = String::new();
    let mut description = None;
    let mut subscribers = None;
    let mut thumbnail_url = None;
    let mut banner_url = None;

    if let Some(header) = find_artist_header(val) {
        name = header
            .get("title")
            .and_then(extract_text)
            .unwrap_or_default();
        description = header
            .get("description")
            .and_then(extract_text)
            .or_else(|| {
                header
                    .pointer("/description/musicDescriptionShelfRenderer/description")
                    .and_then(extract_text)
            });
        subscribers = extract_artist_subscribers(header);

        banner_url = header
            .get("thumbnail")
            .and_then(best_wide_thumbnail)
            .or_else(|| header.get("foregroundThumbnail").and_then(best_wide_thumbnail));

        // Prefer a crisp square avatar (foregroundThumbnail -> header thumbnail -> microformat),
        // falling back to the best available header image when no square crop exists.
        thumbnail_url = header
            .get("foregroundThumbnail")
            .and_then(best_square_thumbnail)
            .or_else(|| header.get("thumbnail").and_then(best_square_thumbnail))
            .or_else(|| {
                val.pointer("/microformat/microformatDataRenderer/thumbnail")
                    .and_then(best_square_thumbnail)
            })
            .or_else(|| header.get("foregroundThumbnail").and_then(best_thumbnail))
            .or_else(|| header.get("thumbnail").and_then(best_thumbnail));

        if banner_url.is_none() {
            banner_url = thumbnail_url.clone();
        }
    }

    if name.is_empty() {
        if let Some(mf_title) = val
            .pointer("/microformat/microformatDataRenderer/title")
            .and_then(extract_text)
        {
            name = mf_title;
        }
    }

    let mut top_songs: Vec<Track> = Vec::new();
    let mut top_songs_browse_id: Option<String> = None;
    let mut albums: Vec<PlaylistSummary> = Vec::new();
    let mut singles: Vec<PlaylistSummary> = Vec::new();
    let mut related_artists: Vec<ArtistSummary> = Vec::new();

    let mut seen_songs: HashSet<String> = HashSet::new();
    let mut seen_albums: HashSet<String> = HashSet::new();
    let mut seen_singles: HashSet<String> = HashSet::new();
    let mut seen_related: HashSet<String> = HashSet::new();

    let sections = val
        .pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .or_else(|| {
            val.pointer("/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        })
        .or_else(|| {
            val.pointer("/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer/contents")
        })
        .and_then(Value::as_array);

    if let Some(sections) = sections {
        for section in sections {
            // Top Songs (`musicShelfRenderer`)
            if let Some(shelf) = section.get("musicShelfRenderer") {
                if top_songs_browse_id.is_none() {
                    top_songs_browse_id = shelf
                        .pointer("/bottomEndpoint/browseEndpoint/browseId")
                        .or_else(|| {
                            shelf.pointer("/title/runs/0/navigationEndpoint/browseEndpoint/browseId")
                        })
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                }

                let default_pid = top_songs_browse_id
                    .as_deref()
                    .map(|bid| derive_playlist_id(bid, None));

                if let Some(items) = shelf.get("contents").and_then(Value::as_array) {
                    for raw in items {
                        let Some(list_item) = raw.get("musicResponsiveListItemRenderer") else {
                            continue;
                        };
                        let Some(HomeItem::Track(mut track)) =
                            parse_responsive_list_item(list_item, default_pid.as_deref())
                        else {
                            continue;
                        };
                        backfill_artist_on_track(&mut track, &name, browse_id, &thumbnail_url);
                        if seen_songs.insert(track.video_id.clone()) {
                            top_songs.push(track);
                        }
                    }
                }
            }

            // Albums / Singles & EPs / Fans Might Also Like (`musicCarouselShelfRenderer`)
            if let Some(carousel) = section.get("musicCarouselShelfRenderer") {
                let shelf_title = carousel
                    .pointer("/header/musicCarouselShelfBasicHeaderRenderer/title")
                    .or_else(|| carousel.pointer("/header/musicShelfBasicHeaderRenderer/title"))
                    .and_then(extract_text)
                    .unwrap_or_default();
                let lower_title = shelf_title.to_ascii_lowercase();

                let is_singles_title =
                    lower_title.contains("single") || lower_title.contains("ep");
                let is_albums_title = !is_singles_title && lower_title.contains("album");
                let is_related_title = lower_title.contains("fans might also like")
                    || lower_title.contains("similar")
                    || lower_title.contains("related")
                    || lower_title.contains("artist");

                let Some(items) = carousel.get("contents").and_then(Value::as_array) else {
                    continue;
                };

                for raw in items {
                    // Check if the item itself is an Artist card (`MUSIC_PAGE_TYPE_ARTIST` / `UC...`).
                    if let Some(artist) = raw
                        .get("musicTwoRowItemRenderer")
                        .and_then(parse_two_row_artist)
                        .or_else(|| {
                            raw.get("musicResponsiveListItemRenderer")
                                .and_then(parse_responsive_list_item_artist)
                        })
                    {
                        if artist.browse_id != browse_id
                            && seen_related.insert(artist.browse_id.clone())
                        {
                            related_artists.push(artist);
                        }
                        continue;
                    }

                    // Skip non-artist items on related-artist shelves.
                    if is_related_title && !is_albums_title && !is_singles_title {
                        continue;
                    }

                    let item_page_type = raw
                        .pointer("/musicTwoRowItemRenderer/navigationEndpoint")
                        .or_else(|| {
                            raw.pointer(
                                "/musicTwoRowItemRenderer/title/runs/0/navigationEndpoint",
                            )
                        })
                        .or_else(|| raw.pointer("/musicResponsiveListItemRenderer/navigationEndpoint"))
                        .and_then(page_type_of_nav);

                    let is_album_item = item_page_type == Some("MUSIC_PAGE_TYPE_ALBUM");
                    if !is_albums_title && !is_singles_title && !is_album_item {
                        // Ignore Videos, Live performances, Featured on, Playlists by Artist, etc.
                        continue;
                    }

                    let parsed = raw
                        .get("musicTwoRowItemRenderer")
                        .and_then(parse_two_row_item)
                        .or_else(|| {
                            raw.get("musicResponsiveListItemRenderer")
                                .and_then(|li| parse_responsive_list_item(li, None))
                        });

                    if let Some(HomeItem::Playlist(mut pl)) = parsed {
                        if pl.browse_id.starts_with("UC") {
                            continue;
                        }
                        if pl.artist_refs.is_empty() && !name.is_empty() {
                            pl.artist_refs.push(ArtistRef {
                                name: name.clone(),
                                browse_id: Some(browse_id.to_string()),
                            });
                        }

                        let target_singles = is_singles_title
                            || (!is_albums_title && {
                                let sub_lower = pl.subtitle.to_ascii_lowercase();
                                sub_lower.contains("single") || sub_lower.contains("ep")
                            });

                        if target_singles {
                            if seen_singles.insert(pl.browse_id.clone()) {
                                singles.push(pl);
                            }
                        } else if seen_albums.insert(pl.browse_id.clone()) {
                            albums.push(pl);
                        }
                    }
                }
            }

            // Fallback About bio (`musicDescriptionShelfRenderer`) when header omits description.
            if description.is_none() {
                if let Some(desc_shelf) = section.get("musicDescriptionShelfRenderer") {
                    description = desc_shelf.get("description").and_then(extract_text);
                }
            }
        }
    }

    ArtistDetail {
        browse_id: browse_id.to_string(),
        name,
        description,
        subscribers,
        thumbnail_url,
        banner_url,
        top_songs,
        top_songs_browse_id,
        albums,
        singles,
        related_artists,
    }
}

fn find_artist_header(val: &Value) -> Option<&Value> {
    for ptr in [
        "/header/musicImmersiveHeaderRenderer",
        "/header/musicVisualHeaderRenderer",
        "/header/musicDetailHeaderRenderer",
        "/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents/0/musicImmersiveHeaderRenderer",
        "/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents/0/musicVisualHeaderRenderer",
    ] {
        if let Some(h) = val.pointer(ptr) {
            return Some(h);
        }
    }
    None
}

fn extract_artist_subscribers(header: &Value) -> Option<String> {
    if let Some(sub_btn) = header.pointer("/subscriptionButton/subscribeButtonRenderer") {
        for key in [
            "longSubscriberCountText",
            "shortSubscriberCountText",
            "subscriberCountText",
            "subscriberCountWithSubscribeText",
        ] {
            if let Some(raw) = sub_btn.get(key).and_then(extract_text) {
                let lower = raw.to_ascii_lowercase();
                if lower.contains("subscriber")
                    || lower.contains("audience")
                    || lower.contains("listener")
                {
                    return Some(raw);
                }
                return Some(format!("{raw} subscribers"));
            }
        }
    }
    header.get("monthlyListenerCount").and_then(extract_text)
}

fn backfill_artist_on_track(
    track: &mut Track,
    artist_name: &str,
    artist_browse_id: &str,
    fallback_thumb: &Option<String>,
) {
    if !artist_name.is_empty() {
        if track.artists.is_empty() {
            track.artists.push(artist_name.to_string());
        }
        if track.artist_refs.is_empty() {
            track.artist_refs.push(ArtistRef {
                name: artist_name.to_string(),
                browse_id: Some(artist_browse_id.to_string()),
            });
        } else {
            for r in &mut track.artist_refs {
                if r.browse_id.is_none() && r.name.eq_ignore_ascii_case(artist_name) {
                    r.browse_id = Some(artist_browse_id.to_string());
                }
            }
        }
    }
    if track.thumbnail_url.is_none() {
        track.thumbnail_url = fallback_thumb.clone();
    }
}

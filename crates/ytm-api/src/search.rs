use std::collections::HashSet;

use serde_json::{json, Map, Value};
use ytm_core::{HomeItem, PlaylistSummary, SearchFilter, SearchResults, Track, YtmError};

use crate::browse::{
    best_thumbnail, derive_playlist_id, extract_like_status, extract_text,
    extract_track_count_from_subtitle, parse_metadata_runs, parse_responsive_list_item,
};
use crate::client::InnerClient;

/// Verified InnerTube search filter `params` values.
pub fn filter_params(filter: SearchFilter) -> Option<&'static str> {
    match filter {
        SearchFilter::All => None,
        SearchFilter::Songs => Some("EgWKAQIIAWoSEAUQCRADEA4QChAEEBAQFRAR"),
        SearchFilter::Albums => Some("EgWKAQIYAWoSEAUQCRADEA4QChAEEBAQFRAR"),
        SearchFilter::Artists => Some("EgWKAQIgAWoSEAUQCRADEA4QChAEEBAQFRAR"),
        SearchFilter::Playlists => Some("EgeKAQQoAEABahIQBRAJEAMQDhAKEAQQEBAVEBE%3D"),
    }
}

pub async fn search(
    client: &InnerClient,
    query: &str,
    filter: SearchFilter,
) -> Result<SearchResults, YtmError> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(SearchResults::default());
    }

    let mut body = Map::new();
    body.insert("query".into(), json!(trimmed));
    if let Some(params) = filter_params(filter) {
        body.insert("params".into(), json!(params));
    }

    let val = client.web_remix_post("search", body, false).await?;
    Ok(parse_search_response(&val))
}

/// Parses an InnerTube `/search` JSON payload into [`SearchResults`].
pub fn parse_search_response(val: &Value) -> SearchResults {
    let mut top_result: Option<HomeItem> = None;
    let mut tracks: Vec<Track> = Vec::new();
    let mut playlists: Vec<PlaylistSummary> = Vec::new();

    let mut seen_tracks = HashSet::new();
    let mut seen_playlists = HashSet::new();

    let sections = val
        .pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .or_else(|| val.pointer("/contents/sectionListRenderer/contents"))
        .and_then(Value::as_array);

    let Some(sections) = sections else {
        return SearchResults::default();
    };

    for section in sections {
        collect_search_section(
            section,
            &mut top_result,
            &mut tracks,
            &mut playlists,
            &mut seen_tracks,
            &mut seen_playlists,
        );
    }

    SearchResults {
        top_result,
        tracks,
        playlists,
    }
}

fn collect_search_section(
    section: &Value,
    top_result: &mut Option<HomeItem>,
    tracks: &mut Vec<Track>,
    playlists: &mut Vec<PlaylistSummary>,
    seen_tracks: &mut HashSet<String>,
    seen_playlists: &mut HashSet<String>,
) {
    if let Some(item_sec) = section.get("itemSectionRenderer") {
        if let Some(contents) = item_sec.get("contents").and_then(Value::as_array) {
            for child in contents {
                collect_search_section(
                    child,
                    top_result,
                    tracks,
                    playlists,
                    seen_tracks,
                    seen_playlists,
                );
            }
        }
    }

    if let Some(list_item) = section.get("musicResponsiveListItemRenderer") {
        record_list_item(list_item, tracks, playlists, seen_tracks, seen_playlists);
    }

    if let Some(card) = section.get("musicCardShelfRenderer") {
        if top_result.is_none() {
            *top_result = parse_card_shelf_top_result(card);
        }
        // Top-result cards often embed nested tracks/items in `contents[]`.
        if let Some(nested) = card.get("contents").and_then(Value::as_array) {
            for raw in nested {
                if let Some(list_item) = raw.get("musicResponsiveListItemRenderer") {
                    record_list_item(list_item, tracks, playlists, seen_tracks, seen_playlists);
                }
            }
        }
    }

    if let Some(shelf) = section.get("musicShelfRenderer") {
        if let Some(items) = shelf.get("contents").and_then(Value::as_array) {
            for raw in items {
                if let Some(list_item) = raw.get("musicResponsiveListItemRenderer") {
                    record_list_item(list_item, tracks, playlists, seen_tracks, seen_playlists);
                }
            }
        }
    }
}

fn record_list_item(
    list_item: &Value,
    tracks: &mut Vec<Track>,
    playlists: &mut Vec<PlaylistSummary>,
    seen_tracks: &mut HashSet<String>,
    seen_playlists: &mut HashSet<String>,
) {
    match parse_responsive_list_item(list_item, None) {
        Some(HomeItem::Track(t)) if seen_tracks.insert(t.video_id.clone()) => {
            tracks.push(t);
        }
        Some(HomeItem::Playlist(p)) if seen_playlists.insert(p.browse_id.clone()) => {
            playlists.push(p);
        }
        _ => {}
    }
}

fn parse_card_shelf_top_result(card: &Value) -> Option<HomeItem> {
    let title = card.get("title").and_then(extract_text)?;
    let subtitle = card
        .get("subtitle")
        .and_then(extract_text)
        .unwrap_or_default();
    let thumbnail_url = card
        .get("thumbnail")
        .and_then(best_thumbnail)
        .or_else(|| card.get("thumbnailRenderer").and_then(best_thumbnail));

    let title_nav = card.pointer("/title/runs/0/navigationEndpoint");
    let on_tap = card.get("onTap");
    let nav = title_nav.or(on_tap);

    let button_watch = card
        .get("buttons")
        .and_then(Value::as_array)
        .and_then(|btns| {
            btns.iter().find_map(|b| {
                b.pointer("/buttonRenderer/command/watchEndpoint")
                    .or_else(|| b.pointer("/buttonRenderer/navigationEndpoint/watchEndpoint"))
            })
        });

    let button_watch_playlist = card
        .get("buttons")
        .and_then(Value::as_array)
        .and_then(|btns| {
            btns.iter().find_map(|b| {
                b.pointer("/buttonRenderer/command/watchPlaylistEndpoint/playlistId")
                    .or_else(|| {
                        b.pointer(
                            "/buttonRenderer/navigationEndpoint/watchPlaylistEndpoint/playlistId",
                        )
                    })
                    .and_then(Value::as_str)
            })
        });

    let watch = nav
        .and_then(|n| n.get("watchEndpoint"))
        .or_else(|| {
            if nav.and_then(|n| n.get("browseEndpoint")).is_none() {
                button_watch
            } else {
                None
            }
        });

    if let Some(w) = watch {
        if let Some(video_id) = w
            .get("videoId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            let runs = card
                .pointer("/subtitle/runs")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let (artists, album, duration_secs) = parse_metadata_runs(runs);
            let playlist_id = w
                .get("playlistId")
                .and_then(Value::as_str)
                .map(str::to_string);

            return Some(HomeItem::Track(Track {
                video_id: video_id.to_string(),
                title,
                artists,
                album,
                duration_secs,
                thumbnail_url,
                like_status: extract_like_status(card),
                playlist_id,
                set_video_id: None,
            }));
        }
    }

    let browse_id = nav
        .and_then(|n| n.pointer("/browseEndpoint/browseId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;

    let playlist_id = derive_playlist_id(browse_id, button_watch_playlist);
    let track_count = extract_track_count_from_subtitle(&subtitle);

    Some(HomeItem::Playlist(PlaylistSummary {
        browse_id: browse_id.to_string(),
        playlist_id,
        title,
        subtitle,
        track_count,
        thumbnail_url,
    }))
}

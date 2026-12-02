use std::collections::HashSet;

use serde_json::{json, Map, Value};
use ytm_core::{
    ArtistSummary, HomeItem, PlaylistSummary, SearchFilter, SearchResults, Track, YtmError,
};

use crate::browse::{
    artist_browse_id_of_nav, best_thumbnail, derive_playlist_id, extract_like_status, extract_text,
    extract_track_count_from_subtitle, extract_typed_artist_refs, page_type_of_nav,
    parse_metadata_runs_with_refs, parse_responsive_list_item, parse_responsive_list_item_artist,
};
use crate::client::InnerClient;
use crate::lyrics::clean_artist_name;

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

/// Resolves an artist's `UC...` YouTube Music channel browse ID by searching under
/// [`SearchFilter::Artists`] and selecting the best match.
pub async fn resolve_artist_browse_id(
    client: &InnerClient,
    artist_name: &str,
) -> Result<Option<String>, YtmError> {
    let trimmed = artist_name.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let cleaned = clean_artist_name(trimmed);
    let query = if cleaned.is_empty() {
        trimmed
    } else {
        cleaned.as_str()
    };

    let results = search(client, query, SearchFilter::Artists).await?;
    Ok(pick_best_artist_browse_id(&results, query))
}

/// Picks the best artist `browse_id` from search results: exact case-insensitive match in
/// `top_artist` or `artists`, falling back to `top_artist`, then `artists.first()`.
pub fn pick_best_artist_browse_id(results: &SearchResults, query: &str) -> Option<String> {
    let target = query.trim();
    if let Some(ref top) = results.top_artist {
        if top.name.trim().eq_ignore_ascii_case(target) {
            return Some(top.browse_id.clone());
        }
    }
    if let Some(exact) = results
        .artists
        .iter()
        .find(|a| a.name.trim().eq_ignore_ascii_case(target))
    {
        return Some(exact.browse_id.clone());
    }
    if let Some(ref top) = results.top_artist {
        return Some(top.browse_id.clone());
    }
    results.artists.first().map(|a| a.browse_id.clone())
}

struct SearchAccumulator {
    top_result: Option<HomeItem>,
    top_artist: Option<ArtistSummary>,
    tracks: Vec<Track>,
    playlists: Vec<PlaylistSummary>,
    artists: Vec<ArtistSummary>,
    seen_tracks: HashSet<String>,
    seen_playlists: HashSet<String>,
    seen_artists: HashSet<String>,
}

impl SearchAccumulator {
    fn new() -> Self {
        Self {
            top_result: None,
            top_artist: None,
            tracks: Vec::new(),
            playlists: Vec::new(),
            artists: Vec::new(),
            seen_tracks: HashSet::new(),
            seen_playlists: HashSet::new(),
            seen_artists: HashSet::new(),
        }
    }

    fn into_results(self) -> SearchResults {
        SearchResults {
            top_result: self.top_result,
            top_artist: self.top_artist,
            tracks: self.tracks,
            playlists: self.playlists,
            artists: self.artists,
        }
    }
}

/// Parses an InnerTube `/search` JSON payload into [`SearchResults`].
pub fn parse_search_response(val: &Value) -> SearchResults {
    let sections = val
        .pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .or_else(|| val.pointer("/contents/sectionListRenderer/contents"))
        .and_then(Value::as_array);

    let Some(sections) = sections else {
        return SearchResults::default();
    };

    let mut acc = SearchAccumulator::new();
    for section in sections {
        collect_search_section(section, &mut acc);
    }
    acc.into_results()
}

fn collect_search_section(section: &Value, acc: &mut SearchAccumulator) {
    if let Some(item_sec) = section.get("itemSectionRenderer") {
        if let Some(contents) = item_sec.get("contents").and_then(Value::as_array) {
            for child in contents {
                collect_search_section(child, acc);
            }
        }
    }

    if let Some(list_item) = section.get("musicResponsiveListItemRenderer") {
        record_list_item(list_item, acc);
    }

    if let Some(card) = section.get("musicCardShelfRenderer") {
        match parse_card_shelf_top(card) {
            Some(CardShelfTop::Artist(artist)) if acc.top_artist.is_none() => {
                acc.top_artist = Some(artist);
            }
            Some(CardShelfTop::Item(item)) if acc.top_result.is_none() => {
                acc.top_result = Some(item);
            }
            _ => {}
        }
        // Top-result cards often embed nested tracks/items in `contents[]`.
        if let Some(nested) = card.get("contents").and_then(Value::as_array) {
            for raw in nested {
                if let Some(list_item) = raw.get("musicResponsiveListItemRenderer") {
                    record_list_item(list_item, acc);
                }
            }
        }
    }

    if let Some(shelf) = section.get("musicShelfRenderer") {
        if let Some(items) = shelf.get("contents").and_then(Value::as_array) {
            for raw in items {
                if let Some(list_item) = raw.get("musicResponsiveListItemRenderer") {
                    record_list_item(list_item, acc);
                }
            }
        }
    }
}

fn record_list_item(list_item: &Value, acc: &mut SearchAccumulator) {
    if let Some(artist) = parse_responsive_list_item_artist(list_item) {
        if acc.seen_artists.insert(artist.browse_id.clone()) {
            acc.artists.push(artist);
        }
        return;
    }

    // Do not misclassify user profile channels (`MUSIC_PAGE_TYPE_USER_CHANNEL`) as playlists.
    if list_item
        .get("navigationEndpoint")
        .and_then(page_type_of_nav)
        == Some("MUSIC_PAGE_TYPE_USER_CHANNEL")
    {
        return;
    }

    match parse_responsive_list_item(list_item, None) {
        Some(HomeItem::Track(t)) if acc.seen_tracks.insert(t.video_id.clone()) => {
            acc.tracks.push(t);
        }
        Some(HomeItem::Playlist(p))
            if !p.browse_id.starts_with("UC") && acc.seen_playlists.insert(p.browse_id.clone()) =>
        {
            acc.playlists.push(p);
        }
        _ => {}
    }
}

enum CardShelfTop {
    Item(HomeItem),
    Artist(ArtistSummary),
}

fn parse_card_shelf_top(card: &Value) -> Option<CardShelfTop> {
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

    let subtitle_runs = card
        .pointer("/subtitle/runs")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    if let Some(w) = watch {
        if let Some(video_id) = w
            .get("videoId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            let meta = parse_metadata_runs_with_refs(subtitle_runs);
            let playlist_id = w
                .get("playlistId")
                .and_then(Value::as_str)
                .map(str::to_string);

            return Some(CardShelfTop::Item(HomeItem::Track(Track {
                video_id: video_id.to_string(),
                title,
                artists: meta.artists,
                artist_refs: meta.artist_refs,
                album: meta.album,
                duration_secs: meta.duration_secs,
                thumbnail_url,
                like_status: extract_like_status(card),
                playlist_id,
                set_video_id: None,
            })));
        }
    }

    if let Some(artist_browse_id) = nav.and_then(|n| artist_browse_id_of_nav(n, false)) {
        return Some(CardShelfTop::Artist(ArtistSummary {
            browse_id: artist_browse_id,
            name: title,
            subtitle,
            thumbnail_url,
        }));
    }

    if nav.and_then(page_type_of_nav) == Some("MUSIC_PAGE_TYPE_USER_CHANNEL") {
        return None;
    }

    let browse_id = nav
        .and_then(|n| n.pointer("/browseEndpoint/browseId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;

    let playlist_id = derive_playlist_id(browse_id, button_watch_playlist);
    let track_count = extract_track_count_from_subtitle(&subtitle);
    let artist_refs = extract_typed_artist_refs(subtitle_runs);

    Some(CardShelfTop::Item(HomeItem::Playlist(PlaylistSummary {
        browse_id: browse_id.to_string(),
        playlist_id,
        title,
        subtitle,
        track_count,
        thumbnail_url,
        artist_refs,
    })))
}

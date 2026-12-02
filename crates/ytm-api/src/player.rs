use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use tracing::{debug, warn};
use url::Url;
use ytm_core::{AudioStreamInfo, LikeStatus, NextQueue, Track, YtmError};

use crate::browse::{
    best_thumbnail, extract_like_status, extract_text, parse_duration_str, parse_like_status_str,
    parse_metadata_runs_with_refs,
};
use crate::client::{CachedStream, InnerClient, PlayerClientProfile, YT_API_BASE};

const DEFAULT_STREAM_TTL: Duration = Duration::from_secs(20 * 60);
const MIN_STREAM_TTL: Duration = Duration::from_secs(60);
const MAX_STREAM_TTL: Duration = Duration::from_secs(30 * 60);
const EXPIRE_SAFETY_MARGIN_SECS: u64 = 300;
const MAX_CACHED_STREAMS: usize = 64;

/// Fetches the Up-Next / Radio queue, lyrics browse ID (`MPLYt...`), and active track rating.
pub async fn get_next_queue(
    client: &InnerClient,
    video_id: &str,
    playlist_id: Option<&str>,
) -> Result<NextQueue, YtmError> {
    let effective_playlist_id = playlist_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("RDAMVM{video_id}"));

    let mut body = Map::new();
    body.insert("videoId".into(), json!(video_id));
    body.insert("playlistId".into(), json!(effective_playlist_id));
    body.insert("enablePersistentPlaylistPanel".into(), json!(true));
    body.insert("isAudioOnly".into(), json!(true));

    let val = client.web_remix_post("next", body, false).await?;
    Ok(parse_next_queue_response(&val, &effective_playlist_id))
}

/// Parses an InnerTube `/next` JSON payload into [`NextQueue`].
pub fn parse_next_queue_response(val: &Value, default_playlist_id: &str) -> NextQueue {
    let mut tracks = Vec::new();
    let mut lyrics_browse_id = None;
    let mut selected_track_like_status = None;

    let tabs = val
        .pointer("/contents/singleColumnMusicWatchNextResultsRenderer/tabbedRenderer/watchNextTabbedResultsRenderer/tabs")
        .and_then(Value::as_array);

    if let Some(tabs) = tabs {
        for tab in tabs {
            let Some(tr) = tab.get("tabRenderer") else {
                continue;
            };

            // Check if this tab is the Lyrics tab (`MPLYt...`).
            if lyrics_browse_id.is_none() {
                if let Some(bid) = tr
                    .pointer("/endpoint/browseEndpoint/browseId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    let is_lyrics_title = tr
                        .get("title")
                        .and_then(Value::as_str)
                        .map(|t| t.eq_ignore_ascii_case("lyrics"))
                        .unwrap_or(false);
                    if bid.starts_with("MPLYt") || is_lyrics_title {
                        lyrics_browse_id = Some(bid.to_string());
                    }
                }
            }

            // Extract Up-Next queue tracks from the queue tab.
            if tracks.is_empty() {
                if let Some(panel_items) = tr
                    .pointer("/content/musicQueueRenderer/content/playlistPanelRenderer/contents")
                    .and_then(Value::as_array)
                {
                    for entry in panel_items {
                        let renderer = entry
                            .get("playlistPanelVideoRenderer")
                            .or_else(|| {
                                entry.pointer(
                                    "/playlistPanelVideoWrapperRenderer/primaryRenderer/playlistPanelVideoRenderer",
                                )
                            });
                        if let Some(r) = renderer {
                            if let Some((track, is_selected)) =
                                parse_playlist_panel_video(r, default_playlist_id)
                            {
                                if is_selected && track.like_status != LikeStatus::Indifferent {
                                    selected_track_like_status = Some(track.like_status);
                                }
                                tracks.push(track);
                            }
                        }
                    }
                }
            }
        }
    }

    let like_status = extract_player_overlay_like_status(val).or(selected_track_like_status);

    NextQueue {
        tracks,
        lyrics_browse_id,
        like_status,
    }
}

fn parse_playlist_panel_video(
    renderer: &Value,
    default_playlist_id: &str,
) -> Option<(Track, bool)> {
    let video_id = renderer
        .get("videoId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let title = renderer.get("title").and_then(extract_text)?;

    let byline_runs = renderer
        .pointer("/longBylineText/runs")
        .or_else(|| renderer.pointer("/shortBylineText/runs"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let meta = parse_metadata_runs_with_refs(byline_runs);
    let duration_secs = renderer
        .get("lengthText")
        .and_then(extract_text)
        .and_then(|s| parse_duration_str(&s))
        .or(meta.duration_secs);

    let thumbnail_url = renderer.get("thumbnail").and_then(best_thumbnail);

    let playlist_id = renderer
        .pointer("/navigationEndpoint/watchEndpoint/playlistId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| Some(default_playlist_id.to_string()));

    let set_video_id = renderer
        .get("playlistSetVideoId")
        .and_then(Value::as_str)
        .map(str::to_string);

    let is_selected = renderer
        .get("selected")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let like_status = extract_like_status(renderer);

    Some((
        Track {
            video_id: video_id.to_string(),
            title,
            artists: meta.artists,
            artist_refs: meta.artist_refs,
            album: meta.album,
            duration_secs,
            thumbnail_url,
            like_status,
            playlist_id,
            set_video_id,
        },
        is_selected,
    ))
}

fn extract_player_overlay_like_status(val: &Value) -> Option<LikeStatus> {
    if let Some(actions) = val
        .pointer("/playerOverlays/playerOverlayRenderer/actions")
        .and_then(Value::as_array)
    {
        for action in actions {
            if let Some(status) = action
                .pointer("/likeButtonRenderer/likeStatus")
                .and_then(Value::as_str)
            {
                return Some(parse_like_status_str(status));
            }
        }
    }
    None
}

/// Resolves a direct unciphered audio stream URL with in-memory caching and
/// `VISIONOS` -> refresh `visitorData` + retry `VISIONOS` -> `IOS` -> `ANDROID_VR` fallback.
pub async fn resolve_audio_stream(
    client: &InnerClient,
    video_id: &str,
    force_refresh: bool,
) -> Result<AudioStreamInfo, YtmError> {
    if !force_refresh {
        let cache = client.stream_cache.read().await;
        if let Some(entry) = cache.get(video_id) {
            if Instant::now() < entry.expires_at {
                debug!(video_id, client = %entry.info.client_name, "stream cache hit");
                return Ok(entry.info.clone());
            }
        }
    }

    let mut errors = Vec::new();

    // Attempt 1..=3: VISIONOS (101) — primary client.
    // On the first playback with a newly-minted `visitorData` (or on `force_refresh`),
    // perform a 1-byte mid-file Range probe so the ~10% of `visitorData` A/B buckets that
    // enforce mid-stream 403 PO-tokens are discarded immediately before reaching `audio-engine`.
    // Once a `visitorData` passes the probe, it is marked verified for 6h (0ms overhead thereafter).
    let mut vd_current: Option<String> = None;
    for attempt in 0..3u8 {
        let must_refresh_vd = attempt > 0 || force_refresh;
        let vd = match client.get_visitor_data(must_refresh_vd).await {
            Ok(v) => {
                vd_current = Some(v.clone());
                Some(v)
            }
            Err(err) => {
                warn!(video_id, attempt, error = %err, "visitorData fetch failed");
                vd_current.clone()
            }
        };

        match try_player_client(client, video_id, &client.clients.visionos, vd.as_deref()).await {
            Ok(info) => {
                let needs_probe = match vd.as_deref() {
                    Some(v) => !client.is_visitor_data_verified(v).await,
                    None => true,
                };
                if needs_probe {
                    match probe_mid_range_byte(client, &info).await {
                        Ok(true) => {
                            if let Some(ref v) = vd {
                                client.mark_visitor_data_verified(v).await;
                            }
                            cache_stream(client, video_id, &info).await;
                            return Ok(info);
                        }
                        Ok(false) => {
                            warn!(
                                video_id,
                                attempt,
                                "VISIONOS visitorData hit mid-file 403/410 bucket; minting fresh visitorData"
                            );
                            errors.push(format!(
                                "VISIONOS(attempt {}): mid-range HTTP 403/410",
                                attempt + 1
                            ));
                            continue;
                        }
                        Err(err) => {
                            // Transient network error on probe; still return resolved URL rather than failing.
                            debug!(video_id, error = %err, "mid-range probe skipped due to network error");
                            cache_stream(client, video_id, &info).await;
                            return Ok(info);
                        }
                    }
                } else {
                    cache_stream(client, video_id, &info).await;
                    return Ok(info);
                }
            }
            Err(err) => {
                warn!(
                    video_id,
                    attempt,
                    client = "VISIONOS",
                    error = %err,
                    "VISIONOS player attempt failed"
                );
                errors.push(format!("VISIONOS(attempt {}): {err}", attempt + 1));
            }
        }
    }

    // Fallback: IOS (5).
    match try_player_client(
        client,
        video_id,
        &client.clients.ios,
        vd_current.as_deref(),
    )
    .await
    {
        Ok(info) => {
            cache_stream(client, video_id, &info).await;
            return Ok(info);
        }
        Err(err) => {
            warn!(video_id, client = "IOS", error = %err, "IOS fallback failed");
            errors.push(format!("IOS: {err}"));
        }
    }

    // Fallback: ANDROID_VR (28).
    match try_player_client(
        client,
        video_id,
        &client.clients.android_vr,
        vd_current.as_deref(),
    )
    .await
    {
        Ok(info) => {
            cache_stream(client, video_id, &info).await;
            return Ok(info);
        }
        Err(err) => {
            warn!(video_id, client = "ANDROID_VR", error = %err, "ANDROID_VR fallback failed");
            errors.push(format!("ANDROID_VR: {err}"));
        }
    }

    Err(YtmError::StreamUnavailable(format!(
        "all player clients failed for '{video_id}': {}",
        errors.join("; ")
    )))
}

/// Probes 1 single byte at the midpoint of the audio stream to confirm mid-file Range requests
/// return HTTP 206 rather than HTTP 403/410 (PO-token A/B bucket check).
async fn probe_mid_range_byte(
    client: &InnerClient,
    info: &AudioStreamInfo,
) -> Result<bool, reqwest::Error> {
    let Some(total_len) = info.content_length.filter(|&len| len > 1_048_576) else {
        return Ok(true);
    };
    let mid = total_len / 2;
    let resp = client
        .http
        .get(&info.url)
        .header(reqwest::header::USER_AGENT, &info.user_agent)
        .header(reqwest::header::RANGE, format!("bytes={mid}-{mid}"))
        .send()
        .await?;
    let status = resp.status().as_u16();
    Ok(status != 403 && status != 410)
}

async fn try_player_client(
    client: &InnerClient,
    video_id: &str,
    profile: &PlayerClientProfile,
    visitor_data: Option<&str>,
) -> Result<AudioStreamInfo, YtmError> {
    let mut body = Map::new();
    body.insert("videoId".into(), json!(video_id));
    body.insert("contentCheckOk".into(), json!(true));
    body.insert("racyCheckOk".into(), json!(true));

    // Never send web cookies, Origin, or Referer to non-web `/player`.
    let val = client
        .native_client_post(YT_API_BASE, "player", profile, visitor_data, body)
        .await?;

    select_best_audio_stream(&val, profile)
}

/// Selects the best direct unciphered AAC MP4 stream (`itag 141 -> 140 -> 139`, then pure-Rust fallback)
/// from an InnerTube `/player` JSON payload.
pub fn select_best_audio_stream(
    val: &Value,
    profile: &PlayerClientProfile,
) -> Result<AudioStreamInfo, YtmError> {
    let status = val
        .pointer("/playabilityStatus/status")
        .and_then(Value::as_str)
        .unwrap_or("UNKNOWN");
    if status != "OK" {
        let reason = val
            .pointer("/playabilityStatus/reason")
            .and_then(Value::as_str)
            .unwrap_or("unplayable");
        return Err(YtmError::StreamUnavailable(format!("{status}: {reason}")));
    }

    let formats = val
        .pointer("/streamingData/adaptiveFormats")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            YtmError::StreamUnavailable("player response missing streamingData.adaptiveFormats".into())
        })?;

    let fallback_duration_ms = val
        .pointer("/videoDetails/lengthSeconds")
        .and_then(parse_u64_field)
        .map(|s| s.saturating_mul(1000));

    // Filter to direct unciphered audio formats (must have `url`, no `signatureCipher`/`cipher`).
    let direct_audio: Vec<&Value> = formats
        .iter()
        .filter(|fmt| {
            let has_url = fmt
                .get("url")
                .and_then(Value::as_str)
                .map(|u| !u.trim().is_empty())
                .unwrap_or(false);
            let is_audio = fmt
                .get("mimeType")
                .and_then(Value::as_str)
                .map(|m| m.starts_with("audio/"))
                .unwrap_or(false);
            has_url && is_audio
        })
        .collect();

    if direct_audio.is_empty() {
        return Err(YtmError::StreamUnavailable(
            "no direct unciphered audio streams in adaptiveFormats".into(),
        ));
    }

    // Preferred priority: itag 141 (256k AAC) -> 140 (128k AAC) -> 139 (48k HE-AAC).
    let chosen = [141u32, 140u32, 139u32]
        .into_iter()
        .find_map(|target_itag| {
            direct_audio
                .iter()
                .copied()
                .find(|f| f.get("itag").and_then(Value::as_u64) == Some(u64::from(target_itag)))
        })
        // Secondary fallback: highest-bitrate audio/mp4 format.
        .or_else(|| {
            direct_audio
                .iter()
                .copied()
                .filter(|f| {
                    f.get("mimeType")
                        .and_then(Value::as_str)
                        .map(|m| m.contains("audio/mp4"))
                        .unwrap_or(false)
                })
                .max_by_key(|f| f.get("bitrate").and_then(Value::as_u64).unwrap_or(0))
        })
        // Tertiary fallback: highest-bitrate non-opus audio format (symphonia has no libopus).
        .or_else(|| {
            direct_audio
                .iter()
                .copied()
                .filter(|f| {
                    f.get("mimeType")
                        .and_then(Value::as_str)
                        .map(|m| !m.to_ascii_lowercase().contains("opus"))
                        .unwrap_or(false)
                })
                .max_by_key(|f| f.get("bitrate").and_then(Value::as_u64).unwrap_or(0))
        })
        .ok_or_else(|| {
            YtmError::StreamUnavailable("no compatible pure-Rust audio format (MP4/AAC) found".into())
        })?;

    let url = chosen
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let mime_type = chosen
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or("audio/mp4")
        .to_string();
    let itag = chosen.get("itag").and_then(Value::as_u64).unwrap_or(0) as u32;
    let content_length = chosen.get("contentLength").and_then(parse_u64_field);
    let duration_ms = chosen
        .get("approxDurationMs")
        .and_then(parse_u64_field)
        .or(fallback_duration_ms);
    let bitrate = chosen
        .get("bitrate")
        .and_then(parse_u64_field)
        .map(|b| b as u32);
    let init_range = parse_byte_range(chosen.get("initRange"));
    let index_range = parse_byte_range(chosen.get("indexRange"));

    Ok(AudioStreamInfo {
        url,
        user_agent: profile.user_agent.clone(),
        mime_type,
        itag,
        content_length,
        duration_ms,
        bitrate,
        init_range,
        index_range,
        client_name: profile.client_name.clone(),
    })
}

fn parse_u64_field(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn parse_byte_range(v: Option<&Value>) -> Option<(u64, u64)> {
    let obj = v?;
    let start = obj.get("start").and_then(parse_u64_field)?;
    let end = obj.get("end").and_then(parse_u64_field)?;
    Some((start, end))
}

async fn cache_stream(client: &InnerClient, video_id: &str, info: &AudioStreamInfo) {
    let ttl = compute_stream_ttl(&info.url);
    let mut cache = client.stream_cache.write().await;
    if cache.len() >= MAX_CACHED_STREAMS {
        let now = Instant::now();
        cache.retain(|_, v| v.expires_at > now);
        if cache.len() >= MAX_CACHED_STREAMS {
            if let Some(oldest_key) = cache
                .iter()
                .min_by_key(|(_, v)| v.expires_at)
                .map(|(k, _)| k.clone())
            {
                cache.remove(&oldest_key);
            }
        }
    }
    cache.insert(
        video_id.to_string(),
        CachedStream {
            info: info.clone(),
            expires_at: Instant::now() + ttl,
        },
    );
}

fn compute_stream_ttl(url_str: &str) -> Duration {
    let parsed_expire = Url::parse(url_str).ok().and_then(|u| {
        u.query_pairs()
            .find(|(k, _)| k == "expire")
            .and_then(|(_, v)| v.parse::<u64>().ok())
    });

    if let (Some(expire_ts), Ok(now)) = (
        parsed_expire,
        SystemTime::now().duration_since(UNIX_EPOCH),
    ) {
        let remaining = expire_ts
            .saturating_sub(now.as_secs())
            .saturating_sub(EXPIRE_SAFETY_MARGIN_SECS);
        if remaining > 0 {
            return Duration::from_secs(remaining).clamp(MIN_STREAM_TTL, MAX_STREAM_TTL);
        }
    }
    DEFAULT_STREAM_TTL
}

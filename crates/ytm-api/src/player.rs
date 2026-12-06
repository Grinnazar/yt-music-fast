use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use tokio::sync::Notify;
use tracing::{debug, info, warn};
use url::Url;
use ytm_core::{AudioQuality, AudioStreamInfo, LikeStatus, NextQueue, Track, YtmError};

use crate::auth::{YTM_ORIGIN, YT_ORIGIN};
use crate::browse::{
    best_thumbnail, extract_like_status, extract_text, parse_duration_str, parse_like_status_str,
    parse_metadata_runs_with_refs,
};
use crate::cipher::{self, CipherInput};
use crate::client::{
    CachedStream, InnerClient, PlayerClientProfile, WebRemixClientConfig, YTM_API_BASE, YT_API_BASE,
};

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

/// Strategy order for InnerTube `/player` stream resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlayerStrategy {
    WebRemixAuth,
    TvHtml5Auth,
    WebCreatorAuth,
    VisionOs,
    Ios,
    AndroidVr,
    WebRemixGuest,
}

impl PlayerStrategy {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::WebRemixAuth => "WEB_REMIX(auth)",
            Self::TvHtml5Auth => "TVHTML5(auth)",
            Self::WebCreatorAuth => "WEB_CREATOR(auth)",
            Self::VisionOs => "VISIONOS",
            Self::Ios => "IOS",
            Self::AndroidVr => "ANDROID_VR",
            Self::WebRemixGuest => "WEB_REMIX(guest)",
        }
    }
}

/// Computes the ordered list of `/player` client strategies, promoting any remembered working
/// strategy to index 0 while preserving the relative fallback order of all remaining strategies.
pub(crate) fn ordered_strategies(
    authenticated: bool,
    preferred: Option<&str>,
) -> Vec<PlayerStrategy> {
    let mut base = if authenticated {
        vec![
            PlayerStrategy::WebRemixAuth,
            PlayerStrategy::TvHtml5Auth,
            PlayerStrategy::WebCreatorAuth,
            PlayerStrategy::VisionOs,
            PlayerStrategy::Ios,
            PlayerStrategy::AndroidVr,
        ]
    } else {
        vec![
            PlayerStrategy::VisionOs,
            PlayerStrategy::Ios,
            PlayerStrategy::AndroidVr,
            PlayerStrategy::WebRemixGuest,
        ]
    };

    if let Some(pref) = preferred {
        if let Some(pos) = base.iter().position(|s| s.key() == pref) {
            if pos > 0 {
                let winner = base.remove(pos);
                base.insert(0, winner);
            }
        }
    }
    base
}

#[derive(Debug, Default)]
struct ResolveStageTimings {
    cipher_ms: u64,
    player_api_ms: u64,
    decipher_ms: u64,
    probe_ms: u64,
}

struct InFlightResolveGuard<'a> {
    client: &'a InnerClient,
    cache_key: String,
    notify: Arc<Notify>,
}

impl Drop for InFlightResolveGuard<'_> {
    fn drop(&mut self) {
        let mut map = self
            .client
            .in_flight_resolves
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get(&self.cache_key) {
            if Arc::ptr_eq(existing, &self.notify) {
                map.remove(&self.cache_key);
            }
        }
        drop(map);
        self.notify.notify_waiters();
    }
}

/// Resolves a playable audio stream URL with in-memory caching, in-flight deduplication,
/// and client strategy memory.
///
/// - When signed in: uses authenticated web-family clients (`WEB_REMIX` -> `TVHTML5` -> `WEB_CREATOR`)
///   with `signatureTimestamp` + pure-Rust `base.js` cipher/`n`-parameter resolution (unlocking
///   256 kbps Premium `itag 141` and satisfying YouTube's `LOGIN_REQUIRED` checks), falling back
///   to native clients (`VISIONOS` -> `IOS` -> `ANDROID_VR`) if needed.
/// - When in guest mode: tries native unciphered clients (`VISIONOS` -> `IOS` -> `ANDROID_VR`) first,
///   then falls back to guest `WEB_REMIX` with mandatory mid-file Range verification.
/// - Remembers the last working strategy per auth mode so track switches skip failing clients.
pub async fn resolve_audio_stream(
    client: &InnerClient,
    video_id: &str,
    force_refresh: bool,
) -> Result<AudioStreamInfo, YtmError> {
    let total_t0 = Instant::now();
    let quality = client.audio_quality();
    let cache_key = format!("{video_id}:{}", quality.to_u8());

    let mut _in_flight_guard: Option<InFlightResolveGuard<'_>> = None;

    if !force_refresh {
        if let Some(hit) = lookup_cached_stream(client, &cache_key).await {
            info!(
                video_id,
                ?quality,
                client = %hit.client_name,
                itag = hit.itag,
                cache_hit = true,
                dedup_hit = false,
                total_ms = total_t0.elapsed().as_millis() as u64,
                "resolved audio stream"
            );
            return Ok(hit);
        }

        // In-flight deduplication: if a background prefetch (or concurrent caller) is already
        // resolving this exact `(video_id, quality)`, wait for it rather than firing a duplicate
        // `/player` request. RAII `InFlightResolveGuard` guarantees waiters wake even on abort.
        loop {
            let maybe_waiter = {
                let mut map = client
                    .in_flight_resolves
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(existing) = map.get(&cache_key) {
                    Some(Arc::clone(existing))
                } else {
                    let notify = Arc::new(Notify::new());
                    map.insert(cache_key.clone(), Arc::clone(&notify));
                    _in_flight_guard = Some(InFlightResolveGuard {
                        client,
                        cache_key: cache_key.clone(),
                        notify,
                    });
                    None
                }
            };

            if let Some(waiter) = maybe_waiter {
                // Subscribe before re-checking cache to avoid any missed wakeup window.
                let notified = waiter.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if let Some(hit) = lookup_cached_stream(client, &cache_key).await {
                    info!(
                        video_id,
                        ?quality,
                        client = %hit.client_name,
                        itag = hit.itag,
                        cache_hit = true,
                        dedup_hit = true,
                        total_ms = total_t0.elapsed().as_millis() as u64,
                        "resolved audio stream"
                    );
                    return Ok(hit);
                }
                notified.await;
                if let Some(hit) = lookup_cached_stream(client, &cache_key).await {
                    info!(
                        video_id,
                        ?quality,
                        client = %hit.client_name,
                        itag = hit.itag,
                        cache_hit = false,
                        dedup_hit = true,
                        total_ms = total_t0.elapsed().as_millis() as u64,
                        "resolved audio stream"
                    );
                    return Ok(hit);
                }
                // Previous in-flight attempt failed or was cancelled; loop to claim and retry.
                continue;
            }

            // Re-check cache after claiming the slot in case a previous resolve just populated it.
            if let Some(hit) = lookup_cached_stream(client, &cache_key).await {
                info!(
                    video_id,
                    ?quality,
                    client = %hit.client_name,
                    itag = hit.itag,
                    cache_hit = true,
                    dedup_hit = true,
                    total_ms = total_t0.elapsed().as_millis() as u64,
                    "resolved audio stream"
                );
                return Ok(hit);
            }
            break;
        }
    }

    resolve_audio_stream_uncached(client, video_id, &cache_key, force_refresh, quality, total_t0)
        .await
}

async fn lookup_cached_stream(client: &InnerClient, cache_key: &str) -> Option<AudioStreamInfo> {
    let cache = client.stream_cache.read().await;
    cache
        .get(cache_key)
        .filter(|entry| Instant::now() < entry.expires_at)
        .map(|entry| entry.info.clone())
}

async fn resolve_audio_stream_uncached(
    client: &InnerClient,
    video_id: &str,
    cache_key: &str,
    force_refresh: bool,
    quality: AudioQuality,
    total_t0: Instant,
) -> Result<AudioStreamInfo, YtmError> {
    let session = client.session.read().await.clone();
    let authenticated = session.is_some();
    let preferred = client.preferred_player_client(authenticated).await;
    let strategies = ordered_strategies(authenticated, preferred.as_deref());

    let mut errors = Vec::new();
    let mut saw_login_required = false;
    let mut vd_current: Option<String> = None;

    for strategy in strategies {
        let outcome: Result<(AudioStreamInfo, ResolveStageTimings), YtmError> = match strategy {
            PlayerStrategy::WebRemixAuth => {
                try_web_player_client(
                    client,
                    video_id,
                    YTM_API_BASE,
                    YTM_ORIGIN,
                    &client.clients.web_remix,
                    session.as_ref(),
                    force_refresh,
                    quality,
                )
                .await
            }
            PlayerStrategy::TvHtml5Auth => {
                try_web_player_client(
                    client,
                    video_id,
                    YT_API_BASE,
                    YT_ORIGIN,
                    &client.clients.tvhtml5,
                    session.as_ref(),
                    force_refresh,
                    quality,
                )
                .await
            }
            PlayerStrategy::WebCreatorAuth => {
                try_web_player_client(
                    client,
                    video_id,
                    YT_API_BASE,
                    YT_ORIGIN,
                    &client.clients.web_creator,
                    session.as_ref(),
                    force_refresh,
                    quality,
                )
                .await
            }
            PlayerStrategy::VisionOs => {
                try_visionos_with_retries(
                    client,
                    video_id,
                    authenticated,
                    force_refresh,
                    quality,
                    &mut vd_current,
                    &mut saw_login_required,
                    &mut errors,
                )
                .await
            }
            PlayerStrategy::Ios => {
                try_player_client(
                    client,
                    video_id,
                    &client.clients.ios,
                    vd_current.as_deref(),
                    quality,
                )
                .await
            }
            PlayerStrategy::AndroidVr => {
                try_player_client(
                    client,
                    video_id,
                    &client.clients.android_vr,
                    vd_current.as_deref(),
                    quality,
                )
                .await
            }
            PlayerStrategy::WebRemixGuest => {
                try_web_player_client(
                    client,
                    video_id,
                    YTM_API_BASE,
                    YTM_ORIGIN,
                    &client.clients.web_remix,
                    None,
                    force_refresh,
                    quality,
                )
                .await
            }
        };

        match outcome {
            Ok((info, timings)) => {
                client
                    .set_preferred_player_client(authenticated, strategy.key())
                    .await;
                cache_stream(client, cache_key, &info).await;
                info!(
                    video_id,
                    ?quality,
                    client = %info.client_name,
                    strategy = strategy.key(),
                    itag = info.itag,
                    cache_hit = false,
                    dedup_hit = false,
                    cipher_ms = timings.cipher_ms,
                    player_api_ms = timings.player_api_ms,
                    decipher_ms = timings.decipher_ms,
                    probe_ms = timings.probe_ms,
                    total_ms = total_t0.elapsed().as_millis() as u64,
                    "resolved audio stream"
                );
                return Ok(info);
            }
            Err(err) => {
                // If our remembered preferred strategy failed, clear it so future tracks don't keep trying it first.
                client
                    .clear_preferred_player_client(authenticated, strategy.key())
                    .await;
                if strategy != PlayerStrategy::VisionOs {
                    let msg = err.to_string();
                    if is_login_required_msg(&msg) {
                        saw_login_required = true;
                    }
                    warn!(
                        video_id,
                        client = strategy.key(),
                        error = %err,
                        "player strategy attempt failed"
                    );
                    errors.push(format!("{}: {err}", strategy.key()));
                }
            }
        }
    }

    if saw_login_required {
        if session.is_none() {
            return Err(YtmError::AuthRequired(
                "YouTube requires sign-in on this network to play audio. Please sign in with Google."
                    .into(),
            ));
        }
        let all_auth_web_login_required = errors
            .iter()
            .filter(|e| e.contains("(auth):"))
            .all(|e| is_login_required_msg(e));
        if all_auth_web_login_required {
            return Err(YtmError::AuthRequired(
                "Your YouTube session needs to be refreshed to play audio. Please sign in again."
                    .into(),
            ));
        }
    }

    Err(YtmError::StreamUnavailable(format!(
        "all player clients failed for '{video_id}': {}",
        errors.join("; ")
    )))
}

#[allow(clippy::too_many_arguments)]
async fn try_visionos_with_retries(
    client: &InnerClient,
    video_id: &str,
    authenticated: bool,
    force_refresh: bool,
    quality: AudioQuality,
    vd_current: &mut Option<String>,
    saw_login_required: &mut bool,
    errors: &mut Vec<String>,
) -> Result<(AudioStreamInfo, ResolveStageTimings), YtmError> {
    let visionos_attempts: u8 = if authenticated { 1 } else { 3 };
    let mut last_err: Option<YtmError> = None;

    for attempt in 0..visionos_attempts {
        let must_refresh_vd = attempt > 0 || force_refresh;
        let vd = match client.get_visitor_data(must_refresh_vd).await {
            Ok(v) => {
                *vd_current = Some(v.clone());
                Some(v)
            }
            Err(err) => {
                warn!(video_id, attempt, error = %err, "visitorData fetch failed");
                vd_current.clone()
            }
        };

        match try_player_client(
            client,
            video_id,
            &client.clients.visionos,
            vd.as_deref(),
            quality,
        )
        .await
        {
            Ok((info, mut timings)) => {
                let needs_probe = match vd.as_deref() {
                    Some(v) => !client.is_visitor_data_verified(v).await,
                    None => true,
                };
                if needs_probe {
                    let probe_t0 = Instant::now();
                    let probe_res = probe_mid_range_byte(client, &info).await;
                    timings.probe_ms += probe_t0.elapsed().as_millis() as u64;
                    match probe_res {
                        Ok(true) => {
                            if let Some(ref v) = vd {
                                client.mark_visitor_data_verified(v).await;
                            }
                            return Ok((info, timings));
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
                            last_err = Some(YtmError::StreamUnavailable(
                                "VISIONOS mid-range HTTP 403/410".into(),
                            ));
                            continue;
                        }
                        Err(err) => {
                            debug!(video_id, error = %err, "mid-range probe skipped due to network error");
                            return Ok((info, timings));
                        }
                    }
                } else {
                    return Ok((info, timings));
                }
            }
            Err(err) => {
                let msg = err.to_string();
                if is_login_required_msg(&msg) {
                    *saw_login_required = true;
                }
                warn!(
                    video_id,
                    attempt,
                    client = "VISIONOS",
                    error = %err,
                    "VISIONOS player attempt failed"
                );
                errors.push(format!("VISIONOS(attempt {}): {err}", attempt + 1));
                let is_login = is_login_required_msg(&msg);
                last_err = Some(err);
                if is_login {
                    break;
                }
            }
        }
    }

    Err(last_err.unwrap_or_else(|| YtmError::StreamUnavailable("VISIONOS attempts exhausted".into())))
}

fn is_login_required_msg(msg: &str) -> bool {
    msg.contains("LOGIN_REQUIRED")
        || msg.contains("Sign in to confirm")
        || msg.contains("HTTP 401")
        || msg.contains("authentication required")
}

#[allow(clippy::too_many_arguments)]
async fn try_web_player_client(
    client: &InnerClient,
    video_id: &str,
    base_url: &str,
    origin: &str,
    cfg: &WebRemixClientConfig,
    session: Option<&ytm_core::SessionData>,
    force_refresh: bool,
    quality: AudioQuality,
) -> Result<(AudioStreamInfo, ResolveStageTimings), YtmError> {
    let mut cipher_refreshed = force_refresh;
    let mut timings = ResolveStageTimings::default();

    for attempt in 0..2u8 {
        let cipher_t0 = Instant::now();
        let player_cipher = client.get_player_cipher(cipher_refreshed).await?;
        timings.cipher_ms += cipher_t0.elapsed().as_millis() as u64;

        let mut body = Map::new();
        body.insert("videoId".into(), json!(video_id));
        body.insert("contentCheckOk".into(), json!(true));
        body.insert("racyCheckOk".into(), json!(true));
        body.insert(
            "playbackContext".into(),
            json!({
                "contentPlaybackContext": {
                    "signatureTimestamp": player_cipher.signature_timestamp
                }
            }),
        );

        let api_t0 = Instant::now();
        let val = client
            .web_client_post(
                base_url,
                origin,
                cfg,
                "player",
                body,
                session,
                session.is_some(),
            )
            .await?;
        timings.player_api_ms += api_t0.elapsed().as_millis() as u64;

        let candidate = select_best_audio_candidate(
            &val,
            &cfg.client_name,
            &cfg.user_agent,
            true,
            quality,
        )?;

        let final_url = if !candidate.cipher.s.is_empty() || url_has_n_param(&candidate.cipher.url) {
            let dec_t0 = Instant::now();
            let resolved = cipher::decipher_stream_url(&player_cipher, candidate.cipher).await?;
            timings.decipher_ms += dec_t0.elapsed().as_millis() as u64;
            resolved
        } else {
            candidate.cipher.url
        };

        let info = AudioStreamInfo {
            url: final_url,
            user_agent: cfg.user_agent.clone(),
            mime_type: candidate.mime_type,
            itag: candidate.itag,
            content_length: candidate.content_length,
            duration_ms: candidate.duration_ms,
            bitrate: candidate.bitrate,
            init_range: candidate.init_range,
            index_range: candidate.index_range,
            client_name: cfg.client_name.clone(),
        };

        let needs_probe = session.is_none()
            || force_refresh
            || !client.is_web_client_verified(&cfg.client_name).await;

        if !needs_probe {
            return Ok((info, timings));
        }

        let probe_t0 = Instant::now();
        let probe_res = probe_mid_range_byte(client, &info).await;
        timings.probe_ms += probe_t0.elapsed().as_millis() as u64;

        match probe_res {
            Ok(true) => {
                if session.is_some() {
                    client.mark_web_client_verified(&cfg.client_name).await;
                }
                return Ok((info, timings));
            }
            Ok(false) => {
                client.clear_web_client_verified(&cfg.client_name).await;
                // If YouTube rotated `base.js` while our cipher was cached, refresh once and retry.
                if attempt == 0 && !cipher_refreshed {
                    cipher_refreshed = true;
                    debug!(
                        video_id,
                        client = %cfg.client_name,
                        "web player mid-range returned 403/410; retrying once with refreshed base.js"
                    );
                    continue;
                }
                return Err(YtmError::StreamUnavailable(
                    "mid-range HTTP 403/410 (PO-token or cipher mismatch)".into(),
                ));
            }
            Err(err) => {
                debug!(video_id, client = %cfg.client_name, error = %err, "mid-range probe skipped due to network error");
                return Ok((info, timings));
            }
        }
    }

    Err(YtmError::StreamUnavailable(
        "web player retry exhausted".into(),
    ))
}

fn url_has_n_param(url_str: &str) -> bool {
    Url::parse(url_str)
        .ok()
        .is_some_and(|u| u.query_pairs().any(|(k, v)| k == "n" && !v.is_empty()))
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
        .timeout(Duration::from_secs(5))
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
    quality: AudioQuality,
) -> Result<(AudioStreamInfo, ResolveStageTimings), YtmError> {
    let mut body = Map::new();
    body.insert("videoId".into(), json!(video_id));
    body.insert("contentCheckOk".into(), json!(true));
    body.insert("racyCheckOk".into(), json!(true));

    // Never send web cookies, Origin, or Referer to non-web `/player`.
    let api_t0 = Instant::now();
    let val = client
        .native_client_post(YT_API_BASE, "player", profile, visitor_data, body)
        .await?;
    let player_api_ms = api_t0.elapsed().as_millis() as u64;

    let info = select_best_audio_stream_with_quality(&val, profile, quality)?;
    Ok((
        info,
        ResolveStageTimings {
            player_api_ms,
            ..Default::default()
        },
    ))
}

struct AudioStreamCandidate {
    cipher: CipherInput,
    mime_type: String,
    itag: u32,
    content_length: Option<u64>,
    duration_ms: Option<u64>,
    bitrate: Option<u32>,
    init_range: Option<(u64, u64)>,
    index_range: Option<(u64, u64)>,
}

/// Selects the best direct unciphered AAC MP4 stream using default [`AudioQuality::Auto`].
pub fn select_best_audio_stream(
    val: &Value,
    profile: &PlayerClientProfile,
) -> Result<AudioStreamInfo, YtmError> {
    select_best_audio_stream_with_quality(val, profile, AudioQuality::Auto)
}

/// Selects the best direct unciphered compatible audio stream honoring `quality`.
pub fn select_best_audio_stream_with_quality(
    val: &Value,
    profile: &PlayerClientProfile,
    quality: AudioQuality,
) -> Result<AudioStreamInfo, YtmError> {
    let candidate = select_best_audio_candidate(
        val,
        &profile.client_name,
        &profile.user_agent,
        false,
        quality,
    )?;
    Ok(AudioStreamInfo {
        url: candidate.cipher.url,
        user_agent: profile.user_agent.clone(),
        mime_type: candidate.mime_type,
        itag: candidate.itag,
        content_length: candidate.content_length,
        duration_ms: candidate.duration_ms,
        bitrate: candidate.bitrate,
        init_range: candidate.init_range,
        index_range: candidate.index_range,
        client_name: profile.client_name.clone(),
    })
}

fn is_symphonia_compatible(fmt: &Value) -> bool {
    let Some(mime) = fmt.get("mimeType").and_then(Value::as_str) else {
        return false;
    };
    let lower = mime.to_ascii_lowercase();
    lower.starts_with("audio/")
        && !lower.contains("opus")
        && !lower.contains("ac-3")
        && !lower.contains("ec-3")
        && !lower.contains("ac3")
        && !lower.contains("ec3")
        && !lower.contains("flac")
}

fn is_compatible_mp4_audio(fmt: &Value) -> bool {
    is_symphonia_compatible(fmt)
        && fmt
            .get("mimeType")
            .and_then(Value::as_str)
            .is_some_and(|m| m.to_ascii_lowercase().contains("audio/mp4"))
}

fn bitrate_of(fmt: &Value) -> u64 {
    fmt.get("bitrate").and_then(parse_u64_field).unwrap_or(0)
}

fn find_by_itag<'a>(eligible: &[&'a Value], target_itag: u32) -> Option<&'a Value> {
    eligible
        .iter()
        .copied()
        .find(|f| f.get("itag").and_then(Value::as_u64) == Some(u64::from(target_itag)))
}

fn select_best_audio_candidate(
    val: &Value,
    _client_name: &str,
    _user_agent: &str,
    allow_ciphered: bool,
    quality: AudioQuality,
) -> Result<AudioStreamCandidate, YtmError> {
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

    let eligible_audio: Vec<&Value> = formats
        .iter()
        .filter(|fmt| {
            let is_audio = fmt
                .get("mimeType")
                .and_then(Value::as_str)
                .map(|m| m.starts_with("audio/"))
                .unwrap_or(false);
            if !is_audio {
                return false;
            }
            let has_url = fmt
                .get("url")
                .and_then(Value::as_str)
                .map(|u| !u.trim().is_empty())
                .unwrap_or(false);
            if has_url {
                return true;
            }
            allow_ciphered
                && fmt
                    .get("signatureCipher")
                    .or_else(|| fmt.get("cipher"))
                    .and_then(Value::as_str)
                    .map(|c| !c.trim().is_empty())
                    .unwrap_or(false)
        })
        .collect();

    if eligible_audio.is_empty() {
        let msg = if allow_ciphered {
            "no playable audio streams in adaptiveFormats"
        } else {
            "no direct unciphered audio streams in adaptiveFormats"
        };
        return Err(YtmError::StreamUnavailable(msg.into()));
    }

    let chosen = match quality {
        AudioQuality::High => {
            // Maximize fidelity: highest-bitrate compatible MP4/AAC (>= 192 kbps),
            // then standard AAC priority 141 -> 140 -> 139, then highest compatible audio.
            eligible_audio
                .iter()
                .copied()
                .filter(|f| is_compatible_mp4_audio(f) && bitrate_of(f) >= 192_000)
                .max_by_key(|f| bitrate_of(f))
                .or_else(|| {
                    [141u32, 140u32, 139u32]
                        .into_iter()
                        .find_map(|itag| find_by_itag(&eligible_audio, itag))
                })
                .or_else(|| {
                    eligible_audio
                        .iter()
                        .copied()
                        .filter(|f| is_compatible_mp4_audio(f))
                        .max_by_key(|f| bitrate_of(f))
                })
                .or_else(|| {
                    eligible_audio
                        .iter()
                        .copied()
                        .filter(|f| is_symphonia_compatible(f))
                        .max_by_key(|f| bitrate_of(f))
                })
        }
        AudioQuality::Auto => {
            // Balanced studio default: itag 141 (256k AAC) -> 140 (128k AAC) -> 139 (48k HE-AAC).
            [141u32, 140u32, 139u32]
                .into_iter()
                .find_map(|itag| find_by_itag(&eligible_audio, itag))
                .or_else(|| {
                    eligible_audio
                        .iter()
                        .copied()
                        .filter(|f| is_compatible_mp4_audio(f))
                        .max_by_key(|f| bitrate_of(f))
                })
                .or_else(|| {
                    eligible_audio
                        .iter()
                        .copied()
                        .filter(|f| is_symphonia_compatible(f))
                        .max_by_key(|f| bitrate_of(f))
                })
        }
        AudioQuality::Normal => {
            // Bandwidth-saving ~128 kbps: prefer itag 140 (128k AAC), then compatible MP4
            // in the ~96-160 kbps band, then itag 139 (48k HE-AAC), then lowest-bitrate fallback.
            find_by_itag(&eligible_audio, 140)
                .or_else(|| {
                    eligible_audio
                        .iter()
                        .copied()
                        .filter(|f| {
                            is_compatible_mp4_audio(f)
                                && (96_000..=160_000).contains(&bitrate_of(f))
                        })
                        .max_by_key(|f| bitrate_of(f))
                })
                .or_else(|| find_by_itag(&eligible_audio, 139))
                .or_else(|| {
                    eligible_audio
                        .iter()
                        .copied()
                        .filter(|f| is_compatible_mp4_audio(f))
                        .min_by_key(|f| bitrate_of(f))
                })
                .or_else(|| {
                    eligible_audio
                        .iter()
                        .copied()
                        .filter(|f| is_symphonia_compatible(f))
                        .min_by_key(|f| bitrate_of(f))
                })
        }
    }
    .ok_or_else(|| {
        YtmError::StreamUnavailable("no compatible pure-Rust audio format (MP4/AAC) found".into())
    })?;

    let cipher = if let Some(direct_url) = chosen
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        CipherInput {
            url: direct_url.to_string(),
            sp: String::new(),
            s: String::new(),
        }
    } else {
        let raw_cipher = chosen
            .get("signatureCipher")
            .or_else(|| chosen.get("cipher"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                YtmError::StreamUnavailable("selected format missing url and signatureCipher".into())
            })?;
        cipher::parse_signature_cipher(raw_cipher)?
    };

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

    Ok(AudioStreamCandidate {
        cipher,
        mime_type,
        itag,
        content_length,
        duration_ms,
        bitrate,
        init_range,
        index_range,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_ciphered_itag_141_when_allowed_and_ignores_when_disallowed() {
        let payload = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 140,
                        "url": "https://rr1.googlevideo.com/videoplayback?id=direct140",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 130000
                    },
                    {
                        "itag": 141,
                        "signatureCipher": "s=CIPHER141&sp=sig&url=https%3A%2F%2Frr1.googlevideo.com%2Fvideoplayback%3Fid%3Dcipher141%26n%3Dtestn123",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 256000,
                        "contentLength": "9876543"
                    }
                ]
            }
        });

        let direct_only = select_best_audio_candidate(
            &payload,
            "VISIONOS",
            "ua",
            false,
            AudioQuality::Auto,
        )
        .expect("direct 140");
        assert_eq!(direct_only.itag, 140);
        assert!(direct_only.cipher.s.is_empty());

        let with_cipher = select_best_audio_candidate(
            &payload,
            "WEB_REMIX",
            "ua",
            true,
            AudioQuality::Auto,
        )
        .expect("ciphered 141");
        assert_eq!(with_cipher.itag, 141);
        assert_eq!(with_cipher.cipher.s, "CIPHER141");
        assert_eq!(with_cipher.cipher.sp, "sig");
        assert_eq!(with_cipher.content_length, Some(9_876_543));
        assert!(url_has_n_param(&with_cipher.cipher.url));
    }

    #[test]
    fn audio_quality_preferences_select_expected_streams() {
        let payload = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 251,
                        "url": "https://rr1.googlevideo.com/opus160",
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 160000
                    },
                    {
                        "itag": 328,
                        "url": "https://rr1.googlevideo.com/ec3",
                        "mimeType": "audio/mp4; codecs=\"ec-3\"",
                        "bitrate": 384000
                    },
                    {
                        "itag": 139,
                        "url": "https://rr1.googlevideo.com/aac48",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.5\"",
                        "bitrate": 48800
                    },
                    {
                        "itag": 140,
                        "url": "https://rr1.googlevideo.com/aac128",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 130000
                    },
                    {
                        "itag": 141,
                        "url": "https://rr1.googlevideo.com/aac256",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 256000
                    },
                    {
                        "itag": 999,
                        "url": "https://rr1.googlevideo.com/aac320",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 320000
                    }
                ]
            }
        });

        let profile = PlayerClientProfile::visionos();
        // High prefers highest compatible bitrate (320k mp4a, skipping ec-3 and opus)
        let high = select_best_audio_stream_with_quality(&payload, &profile, AudioQuality::High)
            .expect("high quality");
        assert_eq!(high.itag, 999);
        assert_eq!(high.bitrate, Some(320_000));

        // Auto prefers standard balanced default itag 141 (256k AAC)
        let auto = select_best_audio_stream_with_quality(&payload, &profile, AudioQuality::Auto)
            .expect("auto quality");
        assert_eq!(auto.itag, 141);

        // Normal prefers bandwidth-saving ~128k AAC (itag 140), avoiding 256k/320k
        let normal =
            select_best_audio_stream_with_quality(&payload, &profile, AudioQuality::Normal)
                .expect("normal quality");
        assert_eq!(normal.itag, 140);

        // When only 141 and 139 exist, Normal picks 139 instead of 256k 141
        let sparse = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 141,
                        "url": "https://rr1.googlevideo.com/aac256",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 256000
                    },
                    {
                        "itag": 139,
                        "url": "https://rr1.googlevideo.com/aac48",
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.5\"",
                        "bitrate": 48800
                    }
                ]
            }
        });
        let sparse_normal =
            select_best_audio_stream_with_quality(&sparse, &profile, AudioQuality::Normal)
                .expect("sparse normal");
        assert_eq!(sparse_normal.itag, 139);
        let sparse_high =
            select_best_audio_stream_with_quality(&sparse, &profile, AudioQuality::High)
                .expect("sparse high");
        assert_eq!(sparse_high.itag, 141);
    }

    #[test]
    fn recognizes_login_required_error_messages() {
        assert!(is_login_required_msg(
            "stream unavailable: LOGIN_REQUIRED: Sign in to confirm you’re not a bot"
        ));
        assert!(is_login_required_msg("authentication required: HTTP 401"));
        assert!(!is_login_required_msg("network error: connection reset"));
    }

    #[test]
    fn ordered_strategies_promotes_remembered_client_and_preserves_fallback_order() {
        // Default authenticated order: WEB_REMIX -> TVHTML5 -> WEB_CREATOR -> VISIONOS -> IOS -> ANDROID_VR
        let auth_default = ordered_strategies(true, None);
        assert_eq!(auth_default[0], PlayerStrategy::WebRemixAuth);
        assert_eq!(auth_default[1], PlayerStrategy::TvHtml5Auth);
        assert_eq!(auth_default[2], PlayerStrategy::WebCreatorAuth);

        // Remembering TVHTML5 promotes it to index 0 without losing any fallback.
        let auth_tv = ordered_strategies(true, Some("TVHTML5(auth)"));
        assert_eq!(auth_tv[0], PlayerStrategy::TvHtml5Auth);
        assert_eq!(auth_tv[1], PlayerStrategy::WebRemixAuth);
        assert_eq!(auth_tv[2], PlayerStrategy::WebCreatorAuth);
        assert_eq!(auth_tv.len(), auth_default.len());

        // Default guest order: VISIONOS -> IOS -> ANDROID_VR -> WEB_REMIX(guest)
        let guest_default = ordered_strategies(false, None);
        assert_eq!(guest_default[0], PlayerStrategy::VisionOs);
        assert_eq!(guest_default[1], PlayerStrategy::Ios);

        // Remembering ANDROID_VR in guest mode promotes it to index 0.
        let guest_vr = ordered_strategies(false, Some("ANDROID_VR"));
        assert_eq!(guest_vr[0], PlayerStrategy::AndroidVr);
        assert_eq!(guest_vr[1], PlayerStrategy::VisionOs);
        assert_eq!(guest_vr[2], PlayerStrategy::Ios);
        assert_eq!(guest_vr[3], PlayerStrategy::WebRemixGuest);

        // Unknown or wrong-mode preference leaves default order untouched.
        assert_eq!(ordered_strategies(false, Some("TVHTML5(auth)")), guest_default);
        assert_eq!(ordered_strategies(true, Some("NONEXISTENT")), auth_default);
    }

    #[tokio::test]
    async fn in_flight_resolve_guard_wakes_waiters_and_cleans_up_on_drop() {
        let client = InnerClient::new().expect("client");
        let cache_key = "vid_dedup:0".to_string();
        let notify = Arc::new(Notify::new());
        {
            let mut map = client.in_flight_resolves.lock().unwrap();
            map.insert(cache_key.clone(), Arc::clone(&notify));
        }

        let guard = InFlightResolveGuard {
            client: &client,
            cache_key: cache_key.clone(),
            notify: Arc::clone(&notify),
        };

        let waiter = tokio::spawn({
            let notify = Arc::clone(&notify);
            async move {
                notify.notified().await;
                true
            }
        });
        tokio::task::yield_now().await;

        // Dropping the guard (including on task abort) must remove the map entry and wake waiters.
        drop(guard);
        let woke = tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("waiter should wake immediately")
            .expect("waiter task ok");
        assert!(woke);
        assert!(client.in_flight_resolves.lock().unwrap().is_empty());
    }
}

use reqwest::header::USER_AGENT;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use tracing::{debug, warn};
use url::Url;
use ytm_core::{LyricLine, Lyrics, LyricsSource, Track, YtmError};

use crate::browse::extract_text;
use crate::client::{InnerClient, LRCLIB_API_BASE, LRCLIB_USER_AGENT, YTM_API_BASE};

const LRCLIB_DURATION_TOLERANCE_SECS: f64 = 8.0;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibRecord {
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    plain_lyrics: Option<String>,
    #[serde(default)]
    synced_lyrics: Option<String>,
}

/// Fetches synced karaoke lyrics using the dual-source pipeline:
/// 1. YouTube Music `ANDROID_MUSIC` timed lyrics (`MPLYt...`)
/// 2. LRCLIB (`/api/get` then `/api/search` with cleaned title + ±8s duration match)
/// 3. Plain lyrics fallback (`WEB_REMIX` `browse` on `MPLYt...` or LRCLIB `plainLyrics`)
pub async fn get_lyrics(
    client: &InnerClient,
    track: &Track,
    lyrics_browse_id: Option<&str>,
) -> Result<Lyrics, YtmError> {
    let track_duration_ms = track.duration_secs.map(|s| s.saturating_mul(1000));
    let mut plain_fallback: Option<(String, LyricsSource)> = None;

    // 1. Primary: YouTube Music timed lyrics via ANDROID_MUSIC (client 21).
    if let Some(bid) = lyrics_browse_id.map(str::trim).filter(|s| !s.is_empty()) {
        match fetch_ytm_timed_lyrics(client, bid, track_duration_ms).await {
            Ok(Some(Lyrics::Synced { lines, source })) => {
                return Ok(Lyrics::Synced { lines, source });
            }
            Ok(Some(Lyrics::Plain { text, source })) => {
                plain_fallback = Some((text, source));
            }
            Ok(_) => {}
            Err(err) => {
                warn!(browse_id = bid, error = %err, "ANDROID_MUSIC timed lyrics fetch failed");
            }
        }
    }

    // 2. Fallback: LRCLIB synced lyrics (and instrumental detection).
    match fetch_lrclib_lyrics(client, track, track_duration_ms).await {
        Ok(Some(Lyrics::Synced { lines, source })) => {
            return Ok(Lyrics::Synced { lines, source });
        }
        Ok(Some(Lyrics::Instrumental)) => {
            return Ok(Lyrics::Instrumental);
        }
        Ok(Some(Lyrics::Plain { text, source })) => {
            if plain_fallback.is_none() {
                plain_fallback = Some((text, source));
            }
        }
        Ok(_) => {}
        Err(err) => {
            warn!(title = %track.title, error = %err, "LRCLIB lyrics fetch failed");
        }
    }

    // 3. Plain fallback: WEB_REMIX browse on MPLYt..., then LRCLIB / ANDROID_MUSIC plain text.
    if let Some(bid) = lyrics_browse_id.map(str::trim).filter(|s| !s.is_empty()) {
        match fetch_web_remix_plain_lyrics(client, bid).await {
            Ok(Some(text)) => {
                return Ok(Lyrics::Plain {
                    text,
                    source: LyricsSource::PlainFallback,
                });
            }
            Ok(None) => {}
            Err(err) => {
                debug!(browse_id = bid, error = %err, "WEB_REMIX plain lyrics fallback failed");
            }
        }
    }

    if let Some((text, source)) = plain_fallback {
        return Ok(Lyrics::Plain { text, source });
    }

    Ok(Lyrics::Unavailable)
}

async fn fetch_ytm_timed_lyrics(
    client: &InnerClient,
    lyrics_browse_id: &str,
    track_duration_ms: Option<u64>,
) -> Result<Option<Lyrics>, YtmError> {
    let vd = client.get_visitor_data(false).await.ok();
    let mut body = Map::new();
    body.insert("browseId".into(), json!(lyrics_browse_id));

    let val = client
        .native_client_post(
            YTM_API_BASE,
            "browse",
            &client.clients.android_music,
            vd.as_deref(),
            body,
        )
        .await?;

    let lines = parse_ytm_timed_lyrics_response(&val, track_duration_ms);
    if !lines.is_empty() {
        return Ok(Some(Lyrics::Synced {
            lines,
            source: LyricsSource::YouTubeMusic,
        }));
    }

    if let Some(plain) = parse_plain_lyrics_from_browse(&val) {
        return Ok(Some(Lyrics::Plain {
            text: plain,
            source: LyricsSource::PlainFallback,
        }));
    }

    Ok(None)
}

async fn fetch_web_remix_plain_lyrics(
    client: &InnerClient,
    lyrics_browse_id: &str,
) -> Result<Option<String>, YtmError> {
    let mut body = Map::new();
    body.insert("browseId".into(), json!(lyrics_browse_id));
    let val = client.web_remix_post("browse", body, false).await?;
    Ok(parse_plain_lyrics_from_browse(&val))
}

/// Extracts `timedLyricsData[]` from an `ANDROID_MUSIC` `/browse` payload using the verified
/// direct path first and a recursive key search fallback second.
pub fn parse_ytm_timed_lyrics_response(
    val: &Value,
    track_duration_ms: Option<u64>,
) -> Vec<LyricLine> {
    let direct = val.pointer(
        "/contents/elementRenderer/newElement/type/componentType/model/timedLyricsModel/lyricsData/timedLyricsData",
    );
    let arr = direct
        .and_then(Value::as_array)
        .or_else(|| find_key_recursive(val, "timedLyricsData").and_then(Value::as_array));

    let Some(entries) = arr else {
        return Vec::new();
    };

    let mut lines = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(cue) = entry.get("cueRange") else {
            continue;
        };
        let Some(start_ms) = cue.get("startTimeMilliseconds").and_then(parse_ms_value) else {
            continue;
        };
        let end_ms = cue
            .get("endTimeMilliseconds")
            .and_then(parse_ms_value)
            .unwrap_or(0);
        let text = entry
            .get("lyricLine")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();

        lines.push(LyricLine {
            start_ms,
            end_ms,
            text,
        });
    }

    lines.sort_by_key(|l| l.start_ms);
    fill_missing_end_times(&mut lines, track_duration_ms);
    lines
}

/// Extracts plain lyrics from a `WEB_REMIX` or `ANDROID_MUSIC` `MPLYt...` browse response.
pub fn parse_plain_lyrics_from_browse(val: &Value) -> Option<String> {
    if let Some(desc) = val
        .pointer("/contents/sectionListRenderer/contents/0/musicDescriptionShelfRenderer/description")
        .and_then(extract_text)
    {
        return Some(desc);
    }

    if let Some(shelf) = find_key_recursive(val, "musicDescriptionShelfRenderer") {
        if let Some(desc) = shelf.get("description").and_then(extract_text) {
            return Some(desc);
        }
    }

    None
}

fn find_key_recursive<'a>(val: &'a Value, target_key: &str) -> Option<&'a Value> {
    match val {
        Value::Object(map) => {
            if let Some(found) = map.get(target_key) {
                return Some(found);
            }
            for child in map.values() {
                if let Some(found) = find_key_recursive(child, target_key) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for child in items {
                if let Some(found) = find_key_recursive(child, target_key) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn parse_ms_value(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn fill_missing_end_times(lines: &mut [LyricLine], track_duration_ms: Option<u64>) {
    let len = lines.len();
    for i in 0..len {
        let start = lines[i].start_ms;
        if lines[i].end_ms <= start {
            lines[i].end_ms = if i + 1 < len {
                lines[i + 1].start_ms.max(start)
            } else {
                track_duration_ms
                    .filter(|&d| d >= start)
                    .unwrap_or_else(|| start.saturating_add(5000))
            };
        }
    }
}

async fn fetch_lrclib_lyrics(
    client: &InnerClient,
    track: &Track,
    track_duration_ms: Option<u64>,
) -> Result<Option<Lyrics>, YtmError> {
    let cleaned_title = clean_track_title(&track.title);
    if cleaned_title.is_empty() {
        return Ok(None);
    }
    let cleaned_artist = track
        .artists
        .first()
        .map(|a| clean_artist_name(a))
        .filter(|a| !a.is_empty());

    let mut plain_candidate: Option<String> = None;

    // Step 1: `/api/get` exact lookup when we have an artist name.
    if let Some(ref artist) = cleaned_artist {
        let mut url = Url::parse(&format!("{LRCLIB_API_BASE}/get"))
            .map_err(|e| YtmError::Parse(format!("invalid LRCLIB url: {e}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("artist_name", artist);
            pairs.append_pair("track_name", &cleaned_title);
            if let Some(secs) = track.duration_secs {
                pairs.append_pair("duration", &secs.to_string());
            }
        }

        if let Ok(resp) = client
            .http
            .get(url)
            .header(USER_AGENT, LRCLIB_USER_AGENT)
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(rec) = resp.json::<LrcLibRecord>().await {
                    if let Some(ref synced) = rec.synced_lyrics {
                        let lines = parse_lrc(synced, track_duration_ms);
                        if !lines.is_empty() {
                            return Ok(Some(Lyrics::Synced {
                                lines,
                                source: LyricsSource::LrcLib,
                            }));
                        }
                    }
                    if rec.instrumental {
                        return Ok(Some(Lyrics::Instrumental));
                    }
                    if let Some(plain) = rec.plain_lyrics.filter(|s| !s.trim().is_empty()) {
                        plain_candidate = Some(plain.trim().to_string());
                    }
                }
            }
        }
    }

    // Step 2: `/api/search` fuzzy lookup with duration ±8s matching.
    let query = match cleaned_artist {
        Some(ref artist) => format!("{artist} {cleaned_title}"),
        None => cleaned_title.clone(),
    };

    let mut search_url = Url::parse(&format!("{LRCLIB_API_BASE}/search"))
        .map_err(|e| YtmError::Parse(format!("invalid LRCLIB search url: {e}")))?;
    search_url.query_pairs_mut().append_pair("q", &query);

    let resp = client
        .http
        .get(search_url)
        .header(USER_AGENT, LRCLIB_USER_AGENT)
        .send()
        .await
        .map_err(|e| YtmError::Network(format!("LRCLIB search failed: {e}")))?;

    if !resp.status().is_success() {
        return Ok(plain_candidate.map(|text| Lyrics::Plain {
            text,
            source: LyricsSource::LrcLib,
        }));
    }

    let records: Vec<LrcLibRecord> = resp
        .json()
        .await
        .map_err(|e| YtmError::Parse(format!("LRCLIB search JSON parse failed: {e}")))?;

    if let Some(result) = select_best_lrclib_record(&records, track.duration_secs, track_duration_ms) {
        return Ok(Some(result));
    }

    Ok(plain_candidate.map(|text| Lyrics::Plain {
        text,
        source: LyricsSource::LrcLib,
    }))
}

fn select_best_lrclib_record(
    records: &[LrcLibRecord],
    target_duration_secs: Option<u64>,
    track_duration_ms: Option<u64>,
) -> Option<Lyrics> {
    let duration_diff = |rec: &LrcLibRecord| -> Option<f64> {
        let target = target_duration_secs? as f64;
        let actual = rec.duration?;
        Some((actual - target).abs())
    };

    let within_tolerance = |rec: &LrcLibRecord| -> bool {
        match duration_diff(rec) {
            Some(diff) => diff <= LRCLIB_DURATION_TOLERANCE_SECS,
            None => true,
        }
    };

    // Priority 1: synced lyrics within ±8s duration tolerance, closest duration first.
    let mut synced_candidates: Vec<(f64, &LrcLibRecord)> = records
        .iter()
        .filter(|r| {
            r.synced_lyrics
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
                && within_tolerance(r)
        })
        .map(|r| (duration_diff(r).unwrap_or(0.0), r))
        .collect();

    synced_candidates.sort_by(|a, b| a.0.total_cmp(&b.0));

    for (_, rec) in synced_candidates {
        if let Some(ref synced) = rec.synced_lyrics {
            let lines = parse_lrc(synced, track_duration_ms);
            if !lines.is_empty() {
                return Some(Lyrics::Synced {
                    lines,
                    source: LyricsSource::LrcLib,
                });
            }
        }
    }

    // Priority 2: instrumental match within tolerance.
    if records.iter().any(|r| r.instrumental && within_tolerance(r)) {
        return Some(Lyrics::Instrumental);
    }

    // Priority 3: plain lyrics match within tolerance.
    let mut plain_candidates: Vec<(f64, &str)> = records
        .iter()
        .filter(|r| within_tolerance(r))
        .filter_map(|r| {
            let text = r.plain_lyrics.as_deref()?.trim();
            (!text.is_empty()).then_some((duration_diff(r).unwrap_or(0.0), text))
        })
        .collect();

    plain_candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    plain_candidates.first().map(|(_, text)| Lyrics::Plain {
        text: (*text).to_string(),
        source: LyricsSource::LrcLib,
    })
}

/// Cleans YouTube Music track titles for lyrics lookup by stripping tags such as
/// `(Official Video)`, `[Official Audio]`, `(feat. ...)`, `(Remastered ...)`, etc.
pub fn clean_track_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let chars: Vec<char> = title.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if c == '(' || c == '[' {
            let close = if c == '(' { ')' } else { ']' };
            if let Some(end_rel) = chars[i + 1..].iter().position(|&ch| ch == close) {
                let inner: String = chars[i + 1..i + 1 + end_rel].iter().collect();
                if should_strip_bracketed_segment(&inner) {
                    i = i + 2 + end_rel;
                    continue;
                }
            }
        }
        out.push(c);
        i += 1;
    }

    // Strip unbracketed trailing " feat. ...", " ft. ...", " featuring ...".
    let lower = out.to_ascii_lowercase();
    for marker in [" feat. ", " feat ", " ft. ", " ft ", " featuring "] {
        if let Some(pos) = lower.find(marker) {
            out.truncate(pos);
            break;
        }
    }

    // Collapse duplicate whitespace and trim dangling separators.
    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .trim_end_matches(['-', '–', '—', '|', ' '])
        .trim()
        .to_string()
}

fn should_strip_bracketed_segment(inner: &str) -> bool {
    let lower = inner.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    let prefixes = [
        "feat.",
        "feat ",
        "ft.",
        "ft ",
        "featuring ",
        "with ",
        "prod.",
        "prod ",
        "official",
        "lyric",
        "lyrics",
        "audio",
        "video",
        "music video",
        "visualizer",
        "remaster",
        "live",
        "explicit",
        "clean",
        "hd",
        "hq",
        "4k",
        "8k",
        "mv",
        "m/v",
        "bonus track",
        "radio edit",
        "single version",
        "album version",
        "original mix",
        "deluxe",
        "from \"",
        "from '",
    ];
    if prefixes.iter().any(|p| lower.starts_with(p)) {
        return true;
    }
    let keywords = [
        "official video",
        "official audio",
        "official music video",
        "official lyric video",
        "official visualizer",
        "lyric video",
        "music video",
        "remastered",
        "remaster",
        "audio only",
        "4k remaster",
        "high quality",
    ];
    keywords.iter().any(|k| lower.contains(k))
}

/// Cleans YouTube Music auto-generated artist suffixes like `" - Topic"`.
pub fn clean_artist_name(artist: &str) -> String {
    let trimmed = artist.trim();
    trimmed
        .strip_suffix(" - Topic")
        .or_else(|| trimmed.strip_suffix(" - topic"))
        .unwrap_or(trimmed)
        .trim()
        .to_string()
}

/// Full LRC parser supporting:
/// - `[mm:ss.xx]`, `[mm:ss.xxx]`, `[mm:ss.x]`, `[mm:ss]`, `[mm:ss:xx]`
/// - Multi-tag lines (`[00:12.00][01:04.50]Chorus`)
/// - Metadata tag skipping (`[ar:...]`, `[ti:...]`, `[al:...]`, `[by:...]`, `[length:...]`, etc.)
/// - Optional `[offset:±ms]` adjustment
/// - Stable sorting by `start_ms` and automatic `end_ms` derivation
pub fn parse_lrc(lrc: &str, track_duration_ms: Option<u64>) -> Vec<LyricLine> {
    let mut offset_ms: i64 = 0;
    let mut raw_entries: Vec<(u64, String)> = Vec::new();

    for raw_line in lrc.lines() {
        let mut rest = raw_line.trim();
        if rest.is_empty() {
            continue;
        }

        let mut timestamps: Vec<u64> = Vec::new();
        while rest.starts_with('[') {
            let Some(close_idx) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..close_idx];

            if let Some(ms) = parse_lrc_timestamp(tag) {
                timestamps.push(ms);
                rest = &rest[close_idx + 1..];
            } else if timestamps.is_empty() {
                if let Some(val) = tag
                    .strip_prefix("offset:")
                    .or_else(|| tag.strip_prefix("OFFSET:"))
                {
                    if let Ok(parsed) = val.trim().parse::<i64>() {
                        offset_ms = parsed;
                    }
                }
                rest = &rest[close_idx + 1..];
            } else {
                // Non-timestamp bracket text after a timestamp (e.g. `[00:12.34][Chorus]`) belongs to the lyric text.
                break;
            }
        }

        if timestamps.is_empty() {
            continue;
        }

        let cleaned_text = strip_inline_word_timestamps(rest.trim());
        for ts in timestamps {
            raw_entries.push((ts, cleaned_text.clone()));
        }
    }

    if raw_entries.is_empty() {
        return Vec::new();
    }

    let mut lines: Vec<LyricLine> = raw_entries
        .into_iter()
        .map(|(ts, text)| {
            let adjusted = (ts as i64).saturating_add(offset_ms).max(0) as u64;
            LyricLine {
                start_ms: adjusted,
                end_ms: 0,
                text,
            }
        })
        .collect();

    lines.sort_by_key(|l| l.start_ms);
    fill_missing_end_times(&mut lines, track_duration_ms);
    lines
}

/// Parses an LRC timestamp inside `[...]` (`mm:ss.xx`, `mm:ss.xxx`, `mm:ss.x`, `mm:ss`, `mm:ss:xx`).
fn parse_lrc_timestamp(tag: &str) -> Option<u64> {
    let t = tag.trim();
    let (mins_str, sec_part) = t.split_once(':')?;
    if mins_str.is_empty() || !mins_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mins: u64 = mins_str.parse().ok()?;

    let (secs_str, frac_str) = if let Some((s, f)) = sec_part.split_once('.') {
        (s, Some(f))
    } else if let Some((s, f)) = sec_part.split_once(':') {
        (s, Some(f))
    } else {
        (sec_part, None)
    };

    if secs_str.is_empty() || !secs_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let secs: u64 = secs_str.parse().ok()?;
    if secs >= 60 {
        return None;
    }

    let millis: u64 = match frac_str {
        None => 0,
        Some(f) => {
            if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            match f.len() {
                1 => f.parse::<u64>().ok()?.saturating_mul(100),
                2 => f.parse::<u64>().ok()?.saturating_mul(10),
                3 => f.parse::<u64>().ok()?,
                _ => f[..3].parse::<u64>().ok()?,
            }
        }
    };

    Some(
        mins.saturating_mul(60_000)
            .saturating_add(secs.saturating_mul(1_000))
            .saturating_add(millis),
    )
}

/// Strips enhanced-LRC inline word tags like `<00:12.34>` so the line reads cleanly.
fn strip_inline_word_timestamps(s: &str) -> String {
    if !s.contains('<') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            let mut buf = String::new();
            let mut closed = false;
            for inner in chars.by_ref() {
                if inner == '>' {
                    closed = true;
                    break;
                }
                buf.push(inner);
            }
            if closed && parse_lrc_timestamp(&buf).is_some() {
                continue;
            }
            out.push('<');
            out.push_str(&buf);
            if closed {
                out.push('>');
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

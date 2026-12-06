use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{mpsc as std_mpsc, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use boa_engine::{Context, Source};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tracing::{debug, info, warn};
use url::Url;
use ytm_core::YtmError;

const IFRAME_API_URL: &str = "https://www.youtube.com/iframe_api";
const YTM_HOME_URL: &str = "https://music.youtube.com/";
const PLAYER_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

pub const PLAYER_CIPHER_TTL: Duration = Duration::from_secs(6 * 60 * 60);
pub const PLAYER_CIPHER_MIN_REFRESH_AGE: Duration = Duration::from_secs(5 * 60);

const CIPHER_CACHE_SCHEMA_VERSION: u32 = 1;
const MAX_DISK_CACHE_SCRIPT_BYTES: usize = 512 * 1024;
const MAX_CIPHER_STMT_LEN: usize = 32_768;
const MAX_HELPER_ROOT_TOTAL_BYTES: usize = 8_192;
const MAX_HELPER_TRANSITIVE_BYTES: usize = 16_384;

const PROBE_URL: &str =
    "https://rr1---sn-test.googlevideo.com/videoplayback?expire=1800000000&n=abcDEF1234567890";
const PROBE_SP: &str = "sig";
const PROBE_SIG: &str = "AOq0QJ8wRAIgTESTSIGNATURE1234567890ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijklmnopqrstuvwxyz0123456789";

const BROWSER_SHIM: &str = r#"
var window = globalThis;
var self = globalThis;
var location = { href: "https://www.youtube.com/", hostname: "www.youtube.com", protocol: "https:", origin: "https://www.youtube.com", search: "", hash: "", pathname: "/" };
var navigator = { userAgent: "Mozilla/5.0", language: "en-US", languages: ["en-US"], cookieEnabled: true, plugins: [], mimeTypes: [] };
var document = {
  location: location,
  URL: location.href,
  documentElement: { style: {} },
  createElement: function() { return { style: {}, setAttribute: function(){}, getElementsByTagName: function(){ return []; }, appendChild: function(){}, canPlayType: function(){ return ""; } }; },
  getElementsByTagName: function() { return []; },
  addEventListener: function() {},
  removeEventListener: function() {},
  cookie: ""
};
var XMLHttpRequest = function(){};
var setTimeout = function(){ return 0; };
var clearTimeout = function(){};
var setInterval = function(){ return 0; };
var clearInterval = function(){};
var performance = { now: function(){ return Date.now(); } };
var addEventListener = function(){};
var removeEventListener = function(){};
var matchMedia = function(){ return { matches: false, addListener: function(){}, removeListener: function(){} }; };
var screen = { width: 1920, height: 1080 };
var HTMLMediaElement = function(){};
var MediaSource = function(){};
"#;

/// Cached YouTube web player cipher bundle (typically ~25-40 KiB extracted slice + `sts`).
#[derive(Debug, Clone)]
pub struct PlayerCipher {
    pub player_id: String,
    pub signature_timestamp: u64,
    pub prepared_script: String,
    pub is_sliced: bool,
    pub fetched_at: Instant,
}

impl PlayerCipher {
    pub(crate) fn runtime_cache_key(&self) -> String {
        script_runtime_key(&self.player_id, self.signature_timestamp, &self.prepared_script)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DiskCachedCipher {
    schema_version: u32,
    player_id: String,
    signature_timestamp: u64,
    prepared_script: String,
    is_sliced: bool,
    cached_at_unix: u64,
}

fn script_runtime_key(player_id: &str, sts: u64, script: &str) -> String {
    // Fast FNV-1a 64-bit hash so script changes always invalidate the warm JS context.
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in script.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{player_id}:{sts}:{}:{hash:016x}", script.len())
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Returns the default on-disk cache path for the extracted `base.js` cipher slice.
pub fn cipher_cache_file_path() -> Option<PathBuf> {
    ProjectDirs::from("io", "resona", "resona")
        .map(|dirs| dirs.cache_dir().join("player_cipher.json"))
        .or_else(|| crate::auth::config_dir().ok().map(|d| d.join("player_cipher.json")))
}

/// Loads a fresh, self-verified [`PlayerCipher`] from disk and pre-warms the persistent JS runtime.
pub async fn load_disk_cached_cipher() -> Option<PlayerCipher> {
    let path = cipher_cache_file_path()?;
    load_disk_cached_cipher_from_path(&path).await
}

pub(crate) async fn load_disk_cached_cipher_from_path(path: &Path) -> Option<PlayerCipher> {
    let path_owned = path.to_path_buf();
    let t0 = Instant::now();
    let raw = tokio::task::spawn_blocking(move || fs::read_to_string(&path_owned))
        .await
        .ok()?
        .ok()?;

    let disk: DiskCachedCipher = match serde_json::from_str(&raw) {
        Ok(d) => d,
        Err(err) => {
            debug!(path = %path.display(), error = %err, "ignoring corrupt disk cipher cache");
            return None;
        }
    };

    if disk.schema_version != CIPHER_CACHE_SCHEMA_VERSION
        || disk.player_id.is_empty()
        || disk.prepared_script.is_empty()
        || !disk.is_sliced
        || disk.prepared_script.len() > MAX_DISK_CACHE_SCRIPT_BYTES
    {
        return None;
    }

    let now = unix_now_secs();
    let age_secs = now.saturating_sub(disk.cached_at_unix);
    if age_secs >= PLAYER_CIPHER_TTL.as_secs() {
        debug!(
            player_id = %disk.player_id,
            age_secs,
            "disk cipher cache expired"
        );
        return None;
    }

    let cipher = PlayerCipher {
        player_id: disk.player_id,
        signature_timestamp: disk.signature_timestamp,
        prepared_script: disk.prepared_script,
        is_sliced: disk.is_sliced,
        fetched_at: Instant::now()
            .checked_sub(Duration::from_secs(age_secs))
            .unwrap_or_else(Instant::now),
    };

    if let Err(err) = warm_cipher_runtime(&cipher).await {
        warn!(
            player_id = %cipher.player_id,
            error = %err,
            "disk cipher cache failed self-check; ignoring"
        );
        return None;
    }

    info!(
        player_id = %cipher.player_id,
        sts = cipher.signature_timestamp,
        script_bytes = cipher.prepared_script.len(),
        age_secs,
        warmup_ms = t0.elapsed().as_millis() as u64,
        "loaded and warmed YouTube player cipher from disk cache"
    );
    Some(cipher)
}

pub(crate) fn save_disk_cached_cipher(cipher: &PlayerCipher) {
    if let Some(path) = cipher_cache_file_path() {
        if let Err(err) = save_disk_cached_cipher_to_path(&path, cipher) {
            debug!(path = %path.display(), error = %err, "failed saving disk cipher cache");
        }
    }
}

pub(crate) fn save_disk_cached_cipher_to_path(
    path: &Path,
    cipher: &PlayerCipher,
) -> Result<(), YtmError> {
    if !cipher.is_sliced || cipher.prepared_script.len() > MAX_DISK_CACHE_SCRIPT_BYTES {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let payload = DiskCachedCipher {
        schema_version: CIPHER_CACHE_SCHEMA_VERSION,
        player_id: cipher.player_id.clone(),
        signature_timestamp: cipher.signature_timestamp,
        prepared_script: cipher.prepared_script.clone(),
        is_sliced: cipher.is_sliced,
        cached_at_unix: unix_now_secs(),
    };
    let serialized = serde_json::to_string(&payload)
        .map_err(|e| YtmError::Parse(format!("failed serializing disk cipher cache: {e}")))?;

    let tmp_path = path.with_extension(format!("json.tmp.{}", std::process::id()));
    fs::write(&tmp_path, serialized.as_bytes())?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        // On Windows, rename fails if target exists; fall back to direct write + cleanup.
        let _ = fs::remove_file(&tmp_path);
        fs::write(path, serialized.as_bytes()).map_err(|_| err)?;
    }
    Ok(())
}

// ============================================================================
// Persistent Warm JS Cipher Worker Thread (0% idle CPU, <1ms warm decipher)
// ============================================================================

struct CipherWorkerReq {
    cache_key: String,
    prepared_script: String,
    input: CipherInput,
    reply: oneshot::Sender<Result<String, YtmError>>,
}

struct LoadedJsContext {
    cache_key: String,
    ctx: Context,
}

static CIPHER_WORKER_TX: OnceLock<std_mpsc::Sender<CipherWorkerReq>> = OnceLock::new();

fn cipher_worker_tx() -> &'static std_mpsc::Sender<CipherWorkerReq> {
    CIPHER_WORKER_TX.get_or_init(|| {
        let (tx, rx) = std_mpsc::channel::<CipherWorkerReq>();
        let _ = thread::Builder::new()
            .name("ytm-cipher-js".to_string())
            .spawn(move || run_cipher_worker(rx));
        tx
    })
}

fn run_cipher_worker(rx: std_mpsc::Receiver<CipherWorkerReq>) {
    let mut loaded: Option<LoadedJsContext> = None;

    while let Ok(req) = rx.recv() {
        let res = execute_in_warm_context(
            &mut loaded,
            &req.cache_key,
            &req.prepared_script,
            &req.input,
        );
        let _ = req.reply.send(res);
    }
}

fn execute_in_warm_context(
    loaded: &mut Option<LoadedJsContext>,
    cache_key: &str,
    prepared_script: &str,
    input: &CipherInput,
) -> Result<String, YtmError> {
    let already_warm = loaded
        .as_ref()
        .is_some_and(|entry| entry.cache_key == cache_key);

    if already_warm {
        if let Some(entry) = loaded.as_mut() {
            match call_decipher_in_context(&mut entry.ctx, input) {
                Ok(url) => return Ok(url),
                Err(err) => {
                    // Guard against any unexpected state corruption inside the reused JS realm:
                    // rebuild the context cleanly once before surfacing the error.
                    debug!(error = %err, "warm JS cipher call failed; retrying with fresh context");
                    *loaded = None;
                }
            }
        }
    }

    let mut ctx = Context::default();
    ctx.eval(Source::from_bytes(prepared_script.as_bytes()))
        .map_err(|e| YtmError::StreamUnavailable(format!("JS cipher init failed: {e}")))?;

    let resolved = call_decipher_in_context(&mut ctx, input)?;
    *loaded = Some(LoadedJsContext {
        cache_key: cache_key.to_string(),
        ctx,
    });
    Ok(resolved)
}

/// Pre-initializes and self-verifies `cipher` inside the persistent warm `boa_engine` worker.
pub async fn warm_cipher_runtime(cipher: &PlayerCipher) -> Result<(), YtmError> {
    let probe = CipherInput {
        url: PROBE_URL.to_string(),
        sp: PROBE_SP.to_string(),
        s: PROBE_SIG.to_string(),
    };
    decipher_stream_url(cipher, probe).await.map(|_| ())
}

/// Decoded inputs from an InnerTube format's `signatureCipher` / `cipher` or direct `url`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CipherInput {
    pub url: String,
    pub sp: String,
    pub s: String,
}

/// Parses an InnerTube `signatureCipher` / `cipher` query string (`s=...&sp=sig&url=...`)
/// into its decoded components using the same query-decoding semantics as YouTube's web player.
pub fn parse_signature_cipher(raw: &str) -> Result<CipherInput, YtmError> {
    let mut url_val = None;
    let mut sp_val = None;
    let mut s_val = None;

    for (k, v) in url::form_urlencoded::parse(raw.as_bytes()) {
        match k.as_ref() {
            "url" if !v.trim().is_empty() => url_val = Some(v.into_owned()),
            "sp" if !v.trim().is_empty() => sp_val = Some(v.into_owned()),
            "s" => s_val = Some(v.into_owned()),
            _ => {}
        }
    }

    let url = url_val.ok_or_else(|| {
        YtmError::StreamUnavailable("signatureCipher missing url parameter".into())
    })?;
    let s = s_val.unwrap_or_default();
    let sp = if s.is_empty() {
        String::new()
    } else {
        sp_val.unwrap_or_else(|| "signature".to_string())
    };

    Ok(CipherInput { url, sp, s })
}

/// Downloads YouTube's active web player script (`base.js`), extracts `signatureTimestamp`,
/// builds a minimal self-verified JS cipher slice (with automatic full-script fallback), warms
/// the persistent JS runtime, persists the slice to disk, and returns a ready [`PlayerCipher`].
pub async fn fetch_player_cipher(http: &reqwest::Client) -> Result<PlayerCipher, YtmError> {
    fetch_player_cipher_with_existing(http, None).await
}

/// Discovers YouTube's active player ID (`iframe_api`, ~1 KiB) and reuses `existing` without
/// re-downloading the 3 MB `base.js` if the `player_id` matches and `existing` is already sliced.
pub async fn fetch_player_cipher_with_existing(
    http: &reqwest::Client,
    existing: Option<&PlayerCipher>,
) -> Result<PlayerCipher, YtmError> {
    let total_t0 = Instant::now();
    let (player_id, base_js_url) = discover_player_js_url(http).await?;
    let discover_ms = total_t0.elapsed().as_millis() as u64;

    if let Some(prev) = existing {
        if prev.player_id == player_id && prev.is_sliced {
            let mut refreshed = prev.clone();
            refreshed.fetched_at = Instant::now();
            if warm_cipher_runtime(&refreshed).await.is_ok() {
                let to_save = refreshed.clone();
                let _ = tokio::task::spawn_blocking(move || save_disk_cached_cipher(&to_save)).await;
                info!(
                    player_id = %player_id,
                    discover_ms,
                    total_ms = total_t0.elapsed().as_millis() as u64,
                    "YouTube player ID unchanged; reused cached cipher slice without downloading base.js"
                );
                return Ok(refreshed);
            }
        }
    }

    debug!(player_id = %player_id, url = %base_js_url, discover_ms, "fetching YouTube web player base.js");
    let fetch_t0 = Instant::now();
    let resp = http
        .get(&base_js_url)
        .header(reqwest::header::USER_AGENT, PLAYER_USER_AGENT)
        .send()
        .await
        .map_err(|e| YtmError::Network(format!("base.js request failed: {e}")))?;

    let status = resp.status();
    if !status.is_success() {
        return Err(YtmError::Http {
            status: status.as_u16(),
            message: format!("failed to fetch YouTube player script ({player_id})"),
        });
    }

    let base_js = resp
        .text()
        .await
        .map_err(|e| YtmError::Network(format!("base.js read failed: {e}")))?;
    let base_js_bytes = base_js.len();
    let fetch_ms = fetch_t0.elapsed().as_millis() as u64;

    let signature_timestamp = extract_signature_timestamp(&base_js).ok_or_else(|| {
        YtmError::Parse(format!(
            "YouTube player '{player_id}' missing signatureTimestamp"
        ))
    })?;

    let prep_t0 = Instant::now();
    let player_id_clone = player_id.clone();
    let (sliced_res, full_opt, base_js_fallback) = tokio::task::spawn_blocking(move || {
        let sliced = build_sliced_player_script(&base_js);
        let full = match &sliced {
            Ok(_) => None,
            Err(err) => {
                warn!(
                    player_id = %player_id_clone,
                    error = %err,
                    "could not slice base.js; falling back to full base.js"
                );
                Some(build_full_player_script(&base_js))
            }
        };
        (sliced, full, base_js)
    })
    .await
    .map_err(|e| YtmError::Api(format!("cipher prepare task panicked: {e}")))?;

    let slice_ms = prep_t0.elapsed().as_millis() as u64;

    let verify_t0 = Instant::now();
    let mut chosen: Option<(String, bool)> = None;

    if let Ok(sliced_script) = sliced_res {
        let candidate = PlayerCipher {
            player_id: player_id.clone(),
            signature_timestamp,
            prepared_script: sliced_script.clone(),
            is_sliced: true,
            fetched_at: Instant::now(),
        };
        match warm_cipher_runtime(&candidate).await {
            Ok(()) => {
                chosen = Some((sliced_script, true));
            }
            Err(err) => {
                warn!(
                    player_id = %player_id,
                    error = %err,
                    "minimal base.js cipher slice failed self-check; falling back to full base.js"
                );
            }
        }
    }

    let (prepared_script, is_sliced) = match chosen {
        Some(pair) => pair,
        None => {
            let full_script = match full_opt {
                Some(res) => res?,
                None => tokio::task::spawn_blocking(move || build_full_player_script(&base_js_fallback))
                    .await
                    .map_err(|e| YtmError::Api(format!("cipher full build panicked: {e}")))??,
            };
            let candidate = PlayerCipher {
                player_id: player_id.clone(),
                signature_timestamp,
                prepared_script: full_script.clone(),
                is_sliced: false,
                fetched_at: Instant::now(),
            };
            warm_cipher_runtime(&candidate).await.map_err(|err| {
                YtmError::StreamUnavailable(format!(
                    "full base.js cipher self-check failed for '{player_id}': {err}"
                ))
            })?;
            (full_script, false)
        }
    };
    let verify_ms = verify_t0.elapsed().as_millis() as u64;

    let cipher = PlayerCipher {
        player_id: player_id.clone(),
        signature_timestamp,
        prepared_script,
        is_sliced,
        fetched_at: Instant::now(),
    };

    if is_sliced {
        let to_save = cipher.clone();
        let _ = tokio::task::spawn_blocking(move || save_disk_cached_cipher(&to_save)).await;
    }

    info!(
        player_id = %player_id,
        sts = signature_timestamp,
        base_js_bytes,
        script_bytes = cipher.prepared_script.len(),
        is_sliced,
        discover_ms,
        fetch_ms,
        slice_ms,
        verify_ms,
        total_ms = total_t0.elapsed().as_millis() as u64,
        "prepared and warmed YouTube web player cipher"
    );

    Ok(cipher)
}

/// Deciphers a stream's `signatureCipher` (`s`) and throttle parameter (`n`) using the persistent
/// warm `boa_engine` worker thread (typically <1ms once initialized).
pub async fn decipher_stream_url(
    cipher: &PlayerCipher,
    input: CipherInput,
) -> Result<String, YtmError> {
    let t0 = Instant::now();
    let (reply_tx, reply_rx) = oneshot::channel();
    let req = CipherWorkerReq {
        cache_key: cipher.runtime_cache_key(),
        prepared_script: cipher.prepared_script.clone(),
        input,
        reply: reply_tx,
    };
    cipher_worker_tx()
        .send(req)
        .map_err(|_| YtmError::Api("cipher JS worker channel closed".into()))?;

    let result = reply_rx
        .await
        .map_err(|_| YtmError::Api("cipher JS worker dropped reply".into()))?;
    debug!(
        player_id = %cipher.player_id,
        is_sliced = cipher.is_sliced,
        decipher_ms = t0.elapsed().as_millis() as u64,
        ok = result.is_ok(),
        "deciphered stream URL via warm JS runtime"
    );
    result
}

async fn discover_player_js_url(http: &reqwest::Client) -> Result<(String, String), YtmError> {
    // Primary: lightweight ~1 KB `iframe_api` endpoint.
    if let Ok(resp) = http
        .get(IFRAME_API_URL)
        .header(reqwest::header::USER_AGENT, PLAYER_USER_AGENT)
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(text) = resp.text().await {
                if let Some(player_id) = extract_player_id_from_iframe_api(&text) {
                    let url = format!(
                        "https://www.youtube.com/s/player/{player_id}/player_ias.vflset/en_US/base.js"
                    );
                    return Ok((player_id, url));
                }
            }
        }
    }

    // Fallback: scan YouTube Music homepage for `/s/player/<id>/.../base.js`.
    let resp = http
        .get(YTM_HOME_URL)
        .header(reqwest::header::USER_AGENT, PLAYER_USER_AGENT)
        .send()
        .await
        .map_err(|e| YtmError::Network(format!("failed discovering player JS URL: {e}")))?;

    let status = resp.status();
    let html = resp
        .text()
        .await
        .map_err(|e| YtmError::Network(format!("failed reading player discovery page: {e}")))?;

    if !status.is_success() {
        return Err(YtmError::Http {
            status: status.as_u16(),
            message: "failed discovering YouTube player script".into(),
        });
    }

    extract_player_js_path_from_html(&html).ok_or_else(|| {
        YtmError::Parse("could not locate YouTube player base.js URL".into())
    })
}

pub(crate) fn extract_player_id_from_iframe_api(js: &str) -> Option<String> {
    for marker in ["player\\/", "player/"] {
        let mut search_from = 0;
        while let Some(rel) = js[search_from..].find(marker) {
            let start = search_from + rel + marker.len();
            let rest = &js[start..];
            let id_len = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
                .count();
            if (6..=16).contains(&id_len) {
                let after = &rest[id_len..];
                if after.starts_with("\\/") || after.starts_with('/') {
                    return Some(rest[..id_len].to_string());
                }
            }
            search_from = start;
        }
    }
    None
}

pub(crate) fn extract_player_js_path_from_html(html: &str) -> Option<(String, String)> {
    let mut search_from = 0;
    while let Some(rel) = html[search_from..].find("/s/player/") {
        let start = search_from + rel;
        let rest = &html[start..];
        let end = rest
            .find(['"', '\'', '\\', ' ', '<', '>'])
            .unwrap_or(rest.len());
        let path = &rest[..end];
        if path.ends_with("/base.js") {
            let after_prefix = &path["/s/player/".len()..];
            if let Some((player_id, _)) = after_prefix.split_once('/') {
                if !player_id.is_empty() {
                    return Some((
                        player_id.to_string(),
                        format!("https://www.youtube.com{path}"),
                    ));
                }
            }
        }
        search_from = start + "/s/player/".len();
    }
    None
}

pub(crate) fn extract_signature_timestamp(js: &str) -> Option<u64> {
    let mut search_from = 0;
    while let Some(rel) = js[search_from..].find("signatureTimestamp") {
        let after = &js[search_from + rel + "signatureTimestamp".len()..];
        let trimmed = after.trim_start();
        if let Some(rest) = trimmed.strip_prefix(':') {
            let digits: String = rest
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(sts) = digits.parse::<u64>() {
                if sts > 10_000 {
                    return Some(sts);
                }
            }
        }
        search_from += rel + "signatureTimestamp".len();
    }
    None
}

#[cfg(test)]
pub(crate) fn prepare_and_verify_player_script(
    base_js: &str,
    player_id: &str,
) -> Result<(String, bool), YtmError> {
    let probe = CipherInput {
        url: PROBE_URL.to_string(),
        sp: PROBE_SP.to_string(),
        s: PROBE_SIG.to_string(),
    };

    match build_sliced_player_script(base_js) {
        Ok(sliced) => match decipher_url_sync(&sliced, &probe) {
            Ok(_) => return Ok((sliced, true)),
            Err(err) => {
                warn!(
                    player_id,
                    error = %err,
                    "minimal base.js cipher slice failed self-check; falling back to full base.js"
                );
            }
        },
        Err(err) => {
            warn!(
                player_id,
                error = %err,
                "could not slice base.js; falling back to full base.js"
            );
        }
    }

    let full = build_full_player_script(base_js)?;
    decipher_url_sync(&full, &probe).map_err(|err| {
        YtmError::StreamUnavailable(format!(
            "full base.js cipher self-check failed for '{player_id}': {err}"
        ))
    })?;
    Ok((full, false))
}

fn locate_iife(base_js: &str) -> Result<(String, usize, usize), YtmError> {
    let open = base_js
        .find("(function(")
        .ok_or_else(|| YtmError::Parse("base.js missing IIFE wrapper".into()))?;
    let param_start = open + "(function(".len();
    let param_end = base_js[param_start..]
        .find("){")
        .map(|off| param_start + off)
        .ok_or_else(|| YtmError::Parse("base.js malformed IIFE signature".into()))?;
    let g_param = base_js[param_start..param_end].trim().to_string();
    if g_param.is_empty() || !g_param.bytes().all(is_ident_byte) {
        return Err(YtmError::Parse("base.js invalid IIFE parameter name".into()));
    }
    let body_start = param_end + "){".len();
    let body_end = base_js
        .rfind("})(_yt_player);")
        .or_else(|| base_js.rfind("})(_yt_player)"))
        .ok_or_else(|| YtmError::Parse("base.js missing _yt_player IIFE closing".into()))?;
    if body_end <= body_start {
        return Err(YtmError::Parse("base.js IIFE body range invalid".into()));
    }
    Ok((g_param, body_start, body_end))
}

fn make_decipher_hook(g_param: &str, builder_name: &str) -> String {
    format!(
        ";{g_param}.__resona_decipher=function(u,sp,s){{\
         var o={builder_name}(u,sp,s);\
         if(typeof o===\"string\")return o;\
         for(var k in o){{\
           if(typeof o[k]===\"function\"&&k!==\"get\"&&k!==\"set\"&&k!==\"clone\"){{
             try{{var r=o[k]();if(typeof r===\"string\"&&(r.indexOf(\"https://\")===0||r.indexOf(\"http://\")===0))return r;}}catch(e){{}}\
           }}\
         }}\
         return \"\";\
         }};"
    )
}

fn find_builder_in_text(body: &str, g_param: &str) -> Option<(String, Option<String>)> {
    for needle in [
        ".set(\"alr\",\"yes\")",
        ".set('alr','yes')",
        "[\"set\"](\"alr\",\"yes\")",
    ] {
        let mut search_from = 0;
        while let Some(rel) = body[search_from..].find(needle) {
            let pos = search_from + rel;
            let prefix_start = pos.saturating_sub(240);
            let window = &body[prefix_start..pos];
            // Must construct a URL wrapper via `new <g>.<Class>(a,!0)` inside the same function header.
            let new_prefix = format!("new {g_param}.");
            if let Some(new_rel) = window.rfind(&new_prefix) {
                let after_new = &window[new_rel + new_prefix.len()..];
                let cls_len = after_new.bytes().take_while(|&b| is_ident_byte(b)).count();
                let url_cls = (cls_len > 0).then(|| format!("{g_param}.{}", &after_new[..cls_len]));
                if let Some(eq_fn) = window[..new_rel].rfind("=function(") {
                    let before_eq = &window[..eq_fn];
                    let name_len = before_eq
                        .bytes()
                        .rev()
                        .take_while(|&b| is_ident_byte(b))
                        .count();
                    if name_len > 0 {
                        let name = before_eq[before_eq.len() - name_len..].to_string();
                        return Some((name, url_cls));
                    }
                }
            }
            search_from = pos + needle.len();
        }
    }
    None
}

fn build_full_player_script(base_js: &str) -> Result<String, YtmError> {
    let (g_param, body_start, body_end) = locate_iife(base_js)?;
    let (builder_name, _) = find_builder_in_text(&base_js[body_start..body_end], &g_param)
        .ok_or_else(|| YtmError::Parse("could not locate URL cipher builder in base.js".into()))?;
    let hook = make_decipher_hook(&g_param, &builder_name);

    let mut script = String::with_capacity(BROWSER_SHIM.len() + base_js.len() + hook.len() + 8);
    script.push_str(BROWSER_SHIM);
    script.push('\n');
    script.push_str(&base_js[..body_end]);
    script.push_str(&hook);
    script.push_str(&base_js[body_end..]);
    Ok(script)
}

/// Extracts a ~20-30 KiB dependency-closed slice of `base.js` containing only the URL builder,
/// signature/n-challenge dispatcher functions, string table, and Closure URL helpers.
pub(crate) fn build_sliced_player_script(base_js: &str) -> Result<String, YtmError> {
    let (g_param, body_start, body_end) = locate_iife(base_js)?;
    let body = &base_js[body_start..body_end];
    let stmts = split_top_level_statements(body);

    // 1. Index top-level symbol definitions, tracking Closure `g.k = Foo.prototype;` blocks.
    let mut def_map: HashMap<String, Vec<usize>> = HashMap::new();
    let mut proto_alias: Option<(String, String)> = None;
    let mut aa_info: Option<(String, usize)> = None;
    let mut builder_info: Option<(usize, String, String)> = None;

    let g_dot = format!("{g_param}.");

    for (idx, &st) in stmts.iter().enumerate() {
        // Locate string table (`aa="...signatureCipher...".split(";")`).
        if aa_info.is_none() && st.contains("signatureCipher") && st.contains(".split(") {
            if let Some(name) = extract_string_table_var(st) {
                aa_info = Some((name, idx));
            }
        }

        // Locate URL builder statement (`ZK=function(a,b,c){...new g.nn(a,!0);a.set("alr","yes");...}`).
        if builder_info.is_none()
            && (st.contains(".set(\"alr\",\"yes\")") || st.contains(".set('alr','yes')"))
        {
            if let Some((bname, Some(nn_sym))) = find_builder_in_text(st, &g_param) {
                builder_info = Some((idx, bname, nn_sym));
            }
        }

        // Track Closure prototype alias blocks: `g.k = Foo.prototype;` -> `g.k.bar = ...;`
        if let Some((alias, owner)) = parse_proto_alias_stmt(st, &g_dot) {
            def_map.entry(owner.clone()).or_default().push(idx);
            proto_alias = Some((alias, owner));
            continue;
        }
        if let Some((ref alias, ref owner)) = proto_alias {
            if st.starts_with(alias) && st.as_bytes().get(alias.len()) == Some(&b'.') {
                def_map.entry(owner.clone()).or_default().push(idx);
                continue;
            }
            proto_alias = None;
        }

        index_statement_defs(st, idx, &g_dot, &mut def_map);
    }

    let (aa_name, aa_stmt_idx) = aa_info
        .ok_or_else(|| YtmError::Parse("base.js missing cipher string table".into()))?;
    let (builder_idx, builder_name, nn_sym) = builder_info
        .ok_or_else(|| YtmError::Parse("base.js missing URL cipher builder".into()))?;

    // 2. Collect candidate statements referencing `<aa_name>[`.
    let aa_needle = format!("{aa_name}[");
    let aa_stmts: HashSet<usize> = stmts
        .iter()
        .enumerate()
        .filter_map(|(idx, &st)| {
            if contains_ident_prefix(st, &aa_needle) && st.len() < MAX_CIPHER_STMT_LEN {
                Some(idx)
            } else {
                None
            }
        })
        .collect();

    // 3. BFS 1: Trace cipher closure starting from `builder_stmt` + `nn_sym`.
    let mut cipher_sel: HashSet<usize> = HashSet::new();
    cipher_sel.insert(aa_stmt_idx);
    cipher_sel.insert(builder_idx);

    let mut cq: VecDeque<String> = VecDeque::new();
    let mut cseen: HashSet<String> = HashSet::new();
    for ident in scan_identifiers(stmts[builder_idx], &g_dot) {
        if cseen.insert(ident.clone()) {
            cq.push_back(ident);
        }
    }
    if cseen.insert(nn_sym.clone()) {
        cq.push_back(nn_sym.clone());
    }

    while let Some(sym) = cq.pop_front() {
        let Some(indices) = def_map.get(&sym) else {
            continue;
        };
        for &si in indices {
            let st = stmts[si];
            let is_nn = sym == nn_sym;
            let is_aa = aa_stmts.contains(&si);
            let is_scalar = st.starts_with("var ") && !st.contains("function(") && st.len() < 500;
            if (is_nn || is_aa || is_scalar) && cipher_sel.insert(si) {
                for ident in scan_identifiers(st, &g_dot) {
                    if def_map.contains_key(&ident) && cseen.insert(ident.clone()) {
                        cq.push_back(ident);
                    }
                }
            }
        }
    }

    // 4. BFS 2: Pull in small `<g>.*` helpers referenced by `cipher_sel` (e.g. `g.Ip`, `g.zp`, `g.ec`, `g.Dc`)
    //    and their transitive Closure URL/query helpers (`Fp`, `Fp.prototype.*`, `Ep`, `Gp`, etc.).
    let mut helper_roots: Vec<String> = Vec::new();
    for &si in &cipher_sel {
        for ident in scan_identifiers(stmts[si], &g_dot) {
            if ident.starts_with(&g_dot) && ident != nn_sym {
                if let Some(idxs) = def_map.get(&ident) {
                    let total_sz: usize = idxs.iter().map(|&i| stmts[i].len()).sum();
                    if total_sz < MAX_HELPER_ROOT_TOTAL_BYTES {
                        helper_roots.push(ident);
                    }
                }
            }
        }
    }

    let mut final_sel = cipher_sel.clone();
    let mut hq: VecDeque<String> = VecDeque::new();
    let mut hseen = cseen;
    for root in helper_roots {
        if hseen.insert(root.clone()) || !def_map.get(&root).is_some_and(|v| v.iter().all(|i| final_sel.contains(i))) {
            hq.push_back(root);
        }
    }

    while let Some(sym) = hq.pop_front() {
        let Some(indices) = def_map.get(&sym) else {
            continue;
        };
        for &si in indices {
            if final_sel.insert(si) {
                for ident in scan_identifiers(stmts[si], &g_dot) {
                    if let Some(target_idxs) = def_map.get(&ident) {
                        if !hseen.contains(&ident) {
                            let total_sz: usize = target_idxs.iter().map(|&i| stmts[i].len()).sum();
                            if total_sz < MAX_HELPER_TRANSITIVE_BYTES {
                                hseen.insert(ident.clone());
                                hq.push_back(ident);
                            }
                        }
                    }
                }
            }
        }
    }

    // 5. Stub any remaining non-cipher helper functions called inside `final_sel` (e.g. `oB`, `Lwa`, `Rt`).
    let mut defined_syms: HashSet<&str> = HashSet::new();
    defined_syms.insert(aa_name.as_str());
    for (sym, idxs) in &def_map {
        if idxs.iter().any(|i| final_sel.contains(i)) {
            defined_syms.insert(sym.as_str());
        }
    }

    let mut stubs: Vec<String> = Vec::new();
    let mut stub_seen: HashSet<String> = HashSet::new();
    for &si in &final_sel {
        for fn_name in scan_called_bare_idents(stmts[si]) {
            if def_map.contains_key(&fn_name)
                && !defined_syms.contains(fn_name.as_str())
                && stub_seen.insert(fn_name.clone())
            {
                stubs.push(fn_name);
            }
        }
    }
    stubs.sort();

    let mut ordered: Vec<usize> = final_sel.into_iter().collect();
    ordered.sort_unstable();

    let hook = make_decipher_hook(&g_param, &builder_name);
    let est_size: usize = BROWSER_SHIM.len()
        + ordered.iter().map(|&i| stmts[i].len() + 1).sum::<usize>()
        + hook.len()
        + 512;

    let mut out = String::with_capacity(est_size);
    out.push_str(BROWSER_SHIM);
    out.push_str("\nvar _yt_player={};(function(");
    out.push_str(&g_param);
    out.push_str("){\n");
    // Ensure the string table identifier is declared even if its original `var` decl lived in an earlier statement.
    out.push_str("var ");
    out.push_str(&aa_name);
    out.push_str(";\n");
    for s in &stubs {
        out.push_str("var ");
        out.push_str(s);
        out.push_str("=function(){return true;};\n");
    }
    for si in ordered {
        out.push_str(stmts[si]);
        out.push('\n');
    }
    out.push_str(&hook);
    out.push_str("\n})(_yt_player);\n");

    Ok(out)
}

#[cfg(test)]
pub(crate) fn decipher_url_sync(
    prepared_script: &str,
    input: &CipherInput,
) -> Result<String, YtmError> {
    let mut ctx = Context::default();
    ctx.eval(Source::from_bytes(prepared_script.as_bytes()))
        .map_err(|e| YtmError::StreamUnavailable(format!("JS cipher init failed: {e}")))?;
    call_decipher_in_context(&mut ctx, input)
}

fn call_decipher_in_context(ctx: &mut Context, input: &CipherInput) -> Result<String, YtmError> {
    let url_json = serde_json::to_string(&input.url)
        .map_err(|e| YtmError::Parse(format!("failed serializing URL for cipher: {e}")))?;
    let sp_json = serde_json::to_string(&input.sp)
        .map_err(|e| YtmError::Parse(format!("failed serializing sp for cipher: {e}")))?;
    let s_json = serde_json::to_string(&input.s)
        .map_err(|e| YtmError::Parse(format!("failed serializing s for cipher: {e}")))?;

    let call = format!("_yt_player.__resona_decipher({url_json},{sp_json},{s_json})");
    let val = ctx
        .eval(Source::from_bytes(call.as_bytes()))
        .map_err(|e| YtmError::StreamUnavailable(format!("JS cipher call failed: {e}")))?;

    let resolved = val
        .as_string()
        .ok_or_else(|| {
            YtmError::StreamUnavailable("JS cipher returned non-string result".into())
        })?
        .to_std_string_escaped();

    validate_deciphered_url(input, &resolved)?;
    Ok(resolved)
}

fn validate_deciphered_url(input: &CipherInput, resolved: &str) -> Result<(), YtmError> {
    if !(resolved.starts_with("https://") || resolved.starts_with("http://")) {
        return Err(YtmError::StreamUnavailable(
            "deciphered stream URL is empty or non-HTTP".into(),
        ));
    }

    let parsed_out = Url::parse(resolved).map_err(|e| {
        YtmError::StreamUnavailable(format!("deciphered stream URL is invalid: {e}"))
    })?;

    let out_params: HashMap<String, String> = parsed_out
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    if out_params.contains_key("[object Object]") {
        return Err(YtmError::StreamUnavailable(
            "deciphered stream URL has corrupted query serialization".into(),
        ));
    }

    if !input.s.is_empty() {
        let sp_key = if input.sp.is_empty() {
            "signature"
        } else {
            input.sp.as_str()
        };
        let dec_sig = out_params.get(sp_key).map(String::as_str).unwrap_or("");
        if dec_sig.is_empty() || dec_sig == input.s {
            return Err(YtmError::StreamUnavailable(format!(
                "deciphered stream URL missing or untransformed '{sp_key}' signature"
            )));
        }
    }

    if let Ok(parsed_in) = Url::parse(&input.url) {
        let in_n = parsed_in
            .query_pairs()
            .find(|(k, _)| k == "n")
            .map(|(_, v)| v.into_owned());
        if let Some(in_n) = in_n.filter(|s| s.len() >= 6) {
            let out_n = out_params.get("n").map(String::as_str).unwrap_or("");
            // If YouTube's n-challenge catches an error it returns `<error_prefix> + in_n`,
            // or if a global guard is missing it returns `in_n` unchanged.
            if out_n.is_empty() || out_n == in_n || out_n.ends_with(&in_n) {
                return Err(YtmError::StreamUnavailable(
                    "n-parameter challenge did not transform 'n' cleanly".into(),
                ));
            }
        }
    }

    Ok(())
}

// ============================================================================
// Lightweight Lexical JS Statement Splitter & Identifier Scanner
// ============================================================================

#[inline]
fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

#[inline]
fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn can_precede_regex(prev_non_ws: u8, prev_word: &str) -> bool {
    if matches!(
        prev_non_ws,
        b'=' | b'('
            | b':'
            | b','
            | b';'
            | b'!'
            | b'['
            | b'&'
            | b'|'
            | b'?'
            | b'+'
            | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'^'
            | b'~'
            | b'<'
            | b'>'
            | b'{'
            | b'}'
    ) {
        return true;
    }
    matches!(
        prev_word,
        "return"
            | "case"
            | "throw"
            | "in"
            | "instanceof"
            | "typeof"
            | "void"
            | "delete"
            | "new"
            | "do"
            | "else"
            | "of"
            | "yield"
            | "await"
    )
}

/// Splits a JS block body into top-level `;`-delimited statements while accurately skipping
/// strings, template literals, regex literals, comments, and nested `{}`/`()`/`[]` scopes.
pub(crate) fn split_top_level_statements(src: &str) -> Vec<&str> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut stmts = Vec::new();
    let mut i = 0usize;
    let mut start = 0usize;
    let mut brace = 0usize;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut template_brace_stack: Vec<usize> = Vec::new();
    let mut prev_non_ws: u8 = b';';
    let mut prev_word: &str = "";

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // Single or double quoted string
        if b == b'"' || b == b'\'' {
            let q = b;
            i += 1;
            while i < len && bytes[i] != q {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(len);
            prev_non_ws = b's';
            prev_word = "";
            continue;
        }
        // Template literal `` `...` `` (handles `${...}` interpolations)
        if b == b'`' {
            i += 1;
            while i < len {
                if bytes[i] == b'\\' {
                    i += 2;
                } else if bytes[i] == b'$' && i + 1 < len && bytes[i + 1] == b'{' {
                    template_brace_stack.push(brace);
                    brace += 1;
                    i += 2;
                    prev_non_ws = b'{';
                    prev_word = "";
                    break;
                } else if bytes[i] == b'`' {
                    i += 1;
                    prev_non_ws = b's';
                    prev_word = "";
                    break;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Regex literal `/.../[flags]`
        if b == b'/' && can_precede_regex(prev_non_ws, prev_word) {
            i += 1;
            let mut in_class = false;
            while i < len {
                let rb = bytes[i];
                if rb == b'\\' {
                    i += 2;
                    continue;
                }
                if rb == b'[' {
                    in_class = true;
                } else if rb == b']' {
                    in_class = false;
                } else if rb == b'/' && !in_class {
                    i += 1;
                    while i < len && bytes[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    break;
                }
                i += 1;
            }
            prev_non_ws = b'r';
            prev_word = "";
            continue;
        }
        // Identifier
        if is_ident_start(b) {
            let j_start = i;
            i += 1;
            while i < len && is_ident_byte(bytes[i]) {
                i += 1;
            }
            prev_word = &src[j_start..i];
            prev_non_ws = b'w';
            continue;
        }

        match b {
            b'{' => brace += 1,
            b'}' => {
                brace = brace.saturating_sub(1);
                if template_brace_stack.last().copied() == Some(brace) {
                    template_brace_stack.pop();
                    // Resume scanning the enclosing template literal until next `${` or closing `` ` ``.
                    i += 1;
                    while i < len {
                        if bytes[i] == b'\\' {
                            i += 2;
                        } else if bytes[i] == b'$' && i + 1 < len && bytes[i + 1] == b'{' {
                            template_brace_stack.push(brace);
                            brace += 1;
                            i += 2;
                            prev_non_ws = b'{';
                            prev_word = "";
                            break;
                        } else if bytes[i] == b'`' {
                            i += 1;
                            prev_non_ws = b's';
                            prev_word = "";
                            break;
                        } else {
                            i += 1;
                        }
                    }
                    continue;
                }
            }
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b';' if brace == 0 && paren == 0 && bracket == 0 => {
                let s = src[start..=i].trim();
                if !s.is_empty() {
                    stmts.push(s);
                }
                start = i + 1;
                prev_non_ws = b';';
                prev_word = "";
                i += 1;
                continue;
            }
            _ => {}
        }
        prev_non_ws = b;
        prev_word = "";
        i += 1;
    }

    let rem = src[start..].trim();
    if !rem.is_empty() {
        stmts.push(rem);
    }
    stmts
}

fn extract_string_table_var(stmt: &str) -> Option<String> {
    let pos = stmt.find("signatureCipher")?;
    let before = &stmt[..pos];
    let eq_pos = before.rfind("=\"")
        .or_else(|| before.rfind("='"))?;
    let lhs = before[..eq_pos].trim_end();
    let name_len = lhs
        .bytes()
        .rev()
        .take_while(|&b| is_ident_byte(b))
        .count();
    if name_len == 0 {
        return None;
    }
    Some(lhs[lhs.len() - name_len..].to_string())
}

fn parse_proto_alias_stmt(stmt: &str, g_dot: &str) -> Option<(String, String)> {
    let trimmed = stmt.trim().trim_end_matches(';').trim();
    if !trimmed.starts_with(g_dot) {
        return None;
    }
    let (lhs, rhs) = trimmed.split_once('=')?;
    let lhs = lhs.trim();
    let rhs = rhs.trim();
    if !lhs.starts_with(g_dot) || lhs[g_dot.len()..].contains('.') {
        return None;
    }
    let owner = rhs.strip_suffix(".prototype")?;
    if owner.is_empty() {
        return None;
    }
    let owner_valid = if let Some(rest) = owner.strip_prefix(g_dot) {
        !rest.is_empty() && rest.bytes().all(is_ident_byte)
    } else {
        owner.bytes().all(is_ident_byte)
    };
    owner_valid.then(|| (lhs.to_string(), owner.to_string()))
}

fn index_statement_defs(
    stmt: &str,
    idx: usize,
    g_dot: &str,
    def_map: &mut HashMap<String, Vec<usize>>,
) {
    let trimmed = stmt.trim();

    // `function Foo(...)`
    if let Some(rest) = trimmed.strip_prefix("function ") {
        let rest = rest.trim_start();
        let n = rest.bytes().take_while(|&b| is_ident_byte(b)).count();
        if n > 0 {
            def_map.entry(rest[..n].to_string()).or_default().push(idx);
            return;
        }
    }

    // `var a = ..., b = ...;` (handles both constants/regexes and multi-declarator function/object defs)
    if let Some(after_var) = trimmed.strip_prefix("var ") {
        for name in extract_var_declarator_names(after_var) {
            def_map.entry(name).or_default().push(idx);
        }
        return;
    }

    // `g.Foo = ...`, `g.Foo.prototype... = ...`, `g.Foo[...] = ...`
    if let Some(after_g) = trimmed.strip_prefix(g_dot) {
        let n = after_g.bytes().take_while(|&b| is_ident_byte(b)).count();
        if n > 0 {
            let sym = format!("{g_dot}{}", &after_g[..n]);
            let tail = after_g[n..].trim_start();
            if tail.starts_with('=')
                || tail.starts_with('[')
                || tail.starts_with('.')
            {
                def_map.entry(sym).or_default().push(idx);
            }
        }
        return;
    }

    // `Foo = ...` or `Foo.prototype... = ...`
    let n = trimmed.bytes().take_while(|&b| is_ident_byte(b)).count();
    if n > 0 {
        let sym = &trimmed[..n];
        let tail = trimmed[n..].trim_start();
        if tail.starts_with('=') || tail.starts_with(".prototype") {
            def_map.entry(sym.to_string()).or_default().push(idx);
        }
    }
}

fn extract_var_declarator_names(after_var: &str) -> Vec<String> {
    let bytes = after_var.as_bytes();
    let len = bytes.len();
    let mut names = Vec::new();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut at_decl_start = true;
    let mut prev_non_ws: u8 = b',';

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            let q = b;
            i += 1;
            while i < len && bytes[i] != q {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(len);
            prev_non_ws = b's';
            continue;
        }
        if b == b'/' && matches!(prev_non_ws, b'=' | b'(' | b',' | b'[' | b':' | b'?') {
            i += 1;
            let mut in_class = false;
            while i < len {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'[' {
                    in_class = true;
                } else if bytes[i] == b']' {
                    in_class = false;
                } else if bytes[i] == b'/' && !in_class {
                    i += 1;
                    while i < len && bytes[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    break;
                }
                i += 1;
            }
            prev_non_ws = b'r';
            continue;
        }
        if depth == 0 && at_decl_start && is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_byte(bytes[i]) {
                i += 1;
            }
            let ident = &after_var[start..i];
            let rest = after_var[i..].trim_start();
            if rest.starts_with('=') {
                names.push(ident.to_string());
            }
            at_decl_start = false;
            prev_non_ws = b'w';
            continue;
        }
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => at_decl_start = true,
            _ => {}
        }
        prev_non_ws = b;
        i += 1;
    }
    names
}

fn contains_ident_prefix(stmt: &str, needle: &str) -> bool {
    let mut search_from = 0;
    while let Some(rel) = stmt[search_from..].find(needle) {
        let pos = search_from + rel;
        let preceded_by_ident = pos > 0 && is_ident_byte(stmt.as_bytes()[pos - 1]);
        let preceded_by_dot = pos > 0 && stmt.as_bytes()[pos - 1] == b'.';
        if !preceded_by_ident && !preceded_by_dot {
            return true;
        }
        search_from = pos + needle.len();
    }
    false
}

/// Scans `stmt` (skipping string and regex literals) for referenced `<g>.<ident>` and bare `<ident>` symbols.
fn scan_identifiers(stmt: &str, g_dot: &str) -> HashSet<String> {
    let g_name = g_dot.trim_end_matches('.');
    let bytes = stmt.as_bytes();
    let len = bytes.len();
    let mut out = HashSet::new();
    let mut i = 0usize;
    let mut prev_non_ws: u8 = b';';
    let mut prev_word: &str = "";

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            let q = b;
            i += 1;
            while i < len && bytes[i] != q {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(len);
            prev_non_ws = b's';
            prev_word = "";
            continue;
        }
        if b == b'/' && can_precede_regex(prev_non_ws, prev_word) {
            i += 1;
            let mut in_class = false;
            while i < len {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'[' {
                    in_class = true;
                } else if bytes[i] == b']' {
                    in_class = false;
                } else if bytes[i] == b'/' && !in_class {
                    i += 1;
                    while i < len && bytes[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    break;
                }
                i += 1;
            }
            prev_non_ws = b'r';
            prev_word = "";
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            let preceded_by_dot = prev_non_ws == b'.';
            i += 1;
            while i < len && is_ident_byte(bytes[i]) {
                i += 1;
            }
            let ident = &stmt[start..i];
            // Check `<g>.<prop>`
            if !preceded_by_dot && ident == g_name && i < len && bytes[i] == b'.' {
                let prop_start = i + 1;
                let mut prop_end = prop_start;
                while prop_end < len && is_ident_byte(bytes[prop_end]) {
                    prop_end += 1;
                }
                if prop_end > prop_start {
                    out.insert(stmt[start..prop_end].to_string());
                    i = prop_end;
                    prev_non_ws = b'w';
                    prev_word = &stmt[prop_start..prop_end];
                    continue;
                }
            }

            if !preceded_by_dot {
                // Skip object literal property keys (`key: value`) when not a ternary branch.
                let next_non_ws = stmt[i..].bytes().find(|c| !c.is_ascii_whitespace());
                let is_obj_key = next_non_ws == Some(b':') && matches!(prev_non_ws, b'{' | b',');
                if !is_obj_key && !is_js_keyword(ident) {
                    out.insert(ident.to_string());
                }
            }
            prev_non_ws = b'w';
            prev_word = ident;
            continue;
        }
        prev_non_ws = b;
        prev_word = "";
        i += 1;
    }

    out
}

/// Scans `stmt` for bare function calls `foo(` (not `.foo(`) so unincluded non-cipher checks can be stubbed.
fn scan_called_bare_idents(stmt: &str) -> Vec<String> {
    let bytes = stmt.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut prev_non_ws: u8 = b';';
    let mut prev_word: &str = "";

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            let q = b;
            i += 1;
            while i < len && bytes[i] != q {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(len);
            prev_non_ws = b's';
            prev_word = "";
            continue;
        }
        if b == b'/' && can_precede_regex(prev_non_ws, prev_word) {
            i += 1;
            let mut in_class = false;
            while i < len {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'[' {
                    in_class = true;
                } else if bytes[i] == b']' {
                    in_class = false;
                } else if bytes[i] == b'/' && !in_class {
                    i += 1;
                    while i < len && bytes[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    break;
                }
                i += 1;
            }
            prev_non_ws = b'r';
            prev_word = "";
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            let preceded_by_dot = prev_non_ws == b'.';
            i += 1;
            while i < len && is_ident_byte(bytes[i]) {
                i += 1;
            }
            let ident = &stmt[start..i];
            if !preceded_by_dot && !is_js_keyword(ident) {
                let next_non_ws = stmt[i..].bytes().find(|c| !c.is_ascii_whitespace());
                if next_non_ws == Some(b'(') {
                    out.push(ident.to_string());
                }
            }
            prev_non_ws = b'w';
            prev_word = ident;
            continue;
        }
        prev_non_ws = b;
        prev_word = "";
        i += 1;
    }

    out
}

fn is_js_keyword(word: &str) -> bool {
    matches!(
        word,
        "var"
            | "let"
            | "const"
            | "function"
            | "return"
            | "if"
            | "else"
            | "for"
            | "while"
            | "do"
            | "switch"
            | "case"
            | "default"
            | "break"
            | "continue"
            | "try"
            | "catch"
            | "finally"
            | "throw"
            | "new"
            | "typeof"
            | "void"
            | "delete"
            | "in"
            | "instanceof"
            | "this"
            | "true"
            | "false"
            | "null"
            | "undefined"
            | "Array"
            | "Object"
            | "String"
            | "Number"
            | "Math"
            | "Date"
            | "RegExp"
            | "Map"
            | "Set"
            | "Error"
            | "TypeError"
            | "Promise"
            | "Symbol"
            | "JSON"
            | "encodeURIComponent"
            | "decodeURIComponent"
            | "encodeURI"
            | "decodeURI"
            | "parseInt"
            | "parseFloat"
            | "isNaN"
            | "Infinity"
            | "NaN"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_signature_cipher_query_string() {
        let raw = "s=abc%2F123%3D&sp=sig&url=https%3A%2F%2Frr1.googlevideo.com%2Fvideoplayback%3Fid%3D1%26n%3DtestN123";
        let parsed = parse_signature_cipher(raw).expect("valid signatureCipher");
        assert_eq!(parsed.s, "abc/123=");
        assert_eq!(parsed.sp, "sig");
        assert_eq!(
            parsed.url,
            "https://rr1.googlevideo.com/videoplayback?id=1&n=testN123"
        );

        let default_sp = parse_signature_cipher("s=xyz&url=https%3A%2F%2Fexample.com%2Fv")
            .expect("default sp");
        assert_eq!(default_sp.sp, "signature");
        assert_eq!(default_sp.s, "xyz");
    }

    #[test]
    fn extracts_player_id_and_sts_from_fixtures() {
        let iframe = r#"var scriptUrl = 'https:\/\/www.youtube.com\/s\/player\/21c1f4b5\/www-widgetapi.vflset\/www-widgetapi.js';"#;
        assert_eq!(
            extract_player_id_from_iframe_api(iframe).as_deref(),
            Some("21c1f4b5")
        );

        let html = r#"<script src="/s/player/deadbeef/player_ias.vflset/en_US/base.js"></script>"#;
        assert_eq!(
            extract_player_js_path_from_html(html),
            Some((
                "deadbeef".to_string(),
                "https://www.youtube.com/s/player/deadbeef/player_ias.vflset/en_US/base.js"
                    .to_string()
            ))
        );

        assert_eq!(
            extract_signature_timestamp("foo:1,signatureTimestamp:20787,bar:2"),
            Some(20787)
        );
    }

    #[test]
    fn splits_top_level_statements_past_regex_and_strings() {
        let code = r#"var a="x;y";var re=/[;]/g;foo=function(){var z=`a${1;2}b`;return z;};bar=2;"#;
        let stmts = split_top_level_statements(code);
        assert_eq!(stmts.len(), 4);
        assert_eq!(stmts[0], r#"var a="x;y";"#);
        assert_eq!(stmts[1], "var re=/[;]/g;");
        assert!(stmts[2].starts_with("foo=function()"));
        assert_eq!(stmts[3], "bar=2;");
    }

    #[test]
    fn slices_and_executes_synthetic_youtube_base_js() {
        // Synthetic Closure-style player bundle mimicking YouTube's string-table + builder + prototype alias layout,
        // surrounded by unrelated dead UI code that should be stripped by the slicer.
        let synthetic_base = r#"var _yt_player={};(function(g){
var window=this;
var unrelatedHuge=function(){return "ignore me ".repeat(500);};
aa="signatureCipher;set;reverse;split;join;n;alr;yes;sig;url".split(";");
var Fha=-42;
g.zp=function(u){var q=u.indexOf("?");this.base=q>=0?u.slice(0,q):u;this.qs=new Fp(q>=0?u.slice(q+1):"");};
Fp=function(q){this.raw=q;};
g.k=Fp.prototype;
g.k.toString=function(){return this.raw;};
g.Ip=function(u){return new g.zp(u);};
g.nn=function(u,decodeN){this.orig=u;this.params={};this.decodeN=decodeN;this.parsed=false;};
g.nn.prototype.parse=function(){
  if(this.parsed)return;
  this.parsed=true;
  if(!oB(this.orig))throw new Error("untrusted");
  var p=g.Ip(this.orig);
  this.base=p.base;
  var pairs=p.qs.toString().split("&");
  for(var i=0;i<pairs.length;i++){
    if(!pairs[i])continue;
    var kv=pairs[i].split("=");
    this.params[kv[0]]=kv.slice(1).join("=");
  }
  if(this.decodeN&&this.params[aa[5]]){
    this.params[aa[5]]=Nl(this.params[aa[5]]);
  }
};
g.nn.prototype.set=function(k,v){this.parse();this.params[k]=v;};
g.nn.prototype.nf=function(){
  this.parse();
  var out=[];
  for(var k in this.params){out.push(k+"="+this.params[k]);}
  return this.base+"?"+out.join("&");
};
Nl=function(val){
  if(typeof Fha==="undefined")return val;
  return val[aa[3]]("")[aa[2]]()[aa[4]]("");
};
Kl=function(s){return s[aa[3]]("")[aa[2]]().slice(2)[aa[4]]("");};
oB=function(u){return u.indexOf("googlevideo.com")!==-1;};
ZK=function(a,b,c){b=b===void 0?"":b;c=c===void 0?"":c;a=new g.nn(a,!0);a.set("alr","yes");c&&(c=Kl(decodeURIComponent(c)),a[aa[1]](b,encodeURIComponent(c)));return a;};
})(_yt_player);"#;

        let (prepared, is_sliced) =
            prepare_and_verify_player_script(synthetic_base, "test1234").expect("prepare cipher");
        assert!(is_sliced, "synthetic base.js should use the fast slice");
        assert!(
            !prepared.contains("unrelatedHuge"),
            "unrelated player code must be excluded from slice"
        );

        let out = decipher_url_sync(
            &prepared,
            &CipherInput {
                url: "https://rr1.googlevideo.com/videoplayback?expire=1800000000&n=hello12345"
                    .into(),
                sp: "sig".into(),
                s: "ABCDEFGH".into(),
            },
        )
        .expect("decipher should succeed");

        assert!(out.contains("alr=yes"), "got {out}");
        assert!(out.contains("n=54321olleh"), "n should be reversed: {out}");
        assert!(out.contains("sig=FEDCBA"), "sig should be reversed+sliced: {out}");
    }

    #[test]
    fn validation_rejects_unchanged_or_error_prefixed_n() {
        let input = CipherInput {
            url: "https://rr1.googlevideo.com/videoplayback?n=abcDEF123456".into(),
            sp: "sig".into(),
            s: "ORIGSIG".into(),
        };
        assert!(validate_deciphered_url(
            &input,
            "https://rr1.googlevideo.com/videoplayback?n=abcDEF123456&sig=DECSIG"
        )
        .is_err());
        assert!(validate_deciphered_url(
            &input,
            "https://rr1.googlevideo.com/videoplayback?n=WzHwERR_abcDEF123456&sig=DECSIG"
        )
        .is_err());
        assert!(validate_deciphered_url(
            &input,
            "https://rr1.googlevideo.com/videoplayback?n=TRANSFORMED999&sig=DECSIG"
        )
        .is_ok());
    }

    #[test]
    fn slices_large_n_challenge_statement_above_4500_bytes() {
        // Reproduces YouTube's >4500-byte n-challenge function (`Jq` = ~4.9 KiB in live base.js)
        // that previously triggered fallback to full 3 MB base.js evaluation.
        let padding = "0,".repeat(2600); // >5200 bytes inside the n-challenge statement
        let synthetic_base = format!(
            r#"var _yt_player={{}};(function(g){{
var window=this;
var unrelatedHuge=function(){{return "ignore me ".repeat(500);}};
aa="signatureCipher;set;reverse;split;join;n;alr;yes;sig;url".split(";");
g.nn=function(u,decodeN){{this.orig=u;this.params={{}};this.decodeN=decodeN;this.parsed=false;}};
g.nn.prototype.parse=function(){{
  if(this.parsed)return;
  this.parsed=true;
  var q=this.orig.indexOf("?");
  this.base=q>=0?this.orig.slice(0,q):this.orig;
  var pairs=(q>=0?this.orig.slice(q+1):"").split("&");
  for(var i=0;i<pairs.length;i++){{if(!pairs[i])continue;var kv=pairs[i].split("=");this.params[kv[0]]=kv.slice(1).join("=");}}
  if(this.decodeN&&this.params[aa[5]]){{this.params[aa[5]]=Nl(this.params[aa[5]]);}}
}};
g.nn.prototype.set=function(k,v){{this.parse();this.params[k]=v;}};
g.nn.prototype.nf=function(){{this.parse();var out=[];for(var k in this.params){{out.push(k+"="+this.params[k]);}}return this.base+"?"+out.join("&");}};
Nl=function(val){{var tbl=[{padding}1];return tbl.length>0?val[aa[3]]("")[aa[2]]()[aa[4]](""):val;}};
Kl=function(s){{return s[aa[3]]("")[aa[2]]().slice(2)[aa[4]]("");}};
ZK=function(a,b,c){{b=b===void 0?"":b;c=c===void 0?"":c;a=new g.nn(a,!0);a.set("alr","yes");c&&(c=Kl(decodeURIComponent(c)),a[aa[1]](b,encodeURIComponent(c)));return a;}};
}})(_yt_player);"#
        );

        let (prepared, is_sliced) =
            prepare_and_verify_player_script(&synthetic_base, "big_n_test").expect("prepare");
        assert!(is_sliced, "n-challenge >4.5 KiB must still use fast slice");
        assert!(!prepared.contains("unrelatedHuge"));
    }

    #[tokio::test]
    async fn warm_cipher_worker_and_disk_cache_roundtrip() {
        let synthetic_base = r#"var _yt_player={};(function(g){
var window=this;
aa="signatureCipher;set;reverse;split;join;n;alr;yes;sig;url".split(";");
g.nn=function(u,decodeN){this.orig=u;this.params={};this.decodeN=decodeN;this.parsed=false;};
g.nn.prototype.parse=function(){
  if(this.parsed)return;
  this.parsed=true;
  var q=this.orig.indexOf("?");
  this.base=q>=0?this.orig.slice(0,q):this.orig;
  var pairs=(q>=0?this.orig.slice(q+1):"").split("&");
  for(var i=0;i<pairs.length;i++){if(!pairs[i])continue;var kv=pairs[i].split("=");this.params[kv[0]]=kv.slice(1).join("=");}
  if(this.decodeN&&this.params[aa[5]]){this.params[aa[5]]=Nl(this.params[aa[5]]);}
};
g.nn.prototype.set=function(k,v){this.parse();this.params[k]=v;};
g.nn.prototype.nf=function(){this.parse();var out=[];for(var k in this.params){out.push(k+"="+this.params[k]);}return this.base+"?"+out.join("&");};
Nl=function(val){return val[aa[3]]("")[aa[2]]()[aa[4]]("");};
Kl=function(s){return s[aa[3]]("")[aa[2]]().slice(2)[aa[4]]("");};
ZK=function(a,b,c){b=b===void 0?"":b;c=c===void 0?"":c;a=new g.nn(a,!0);a.set("alr","yes");c&&(c=Kl(decodeURIComponent(c)),a[aa[1]](b,encodeURIComponent(c)));return a;};
})(_yt_player);"#;

        let (prepared, is_sliced) =
            prepare_and_verify_player_script(synthetic_base, "disk1234").expect("prepare");
        assert!(is_sliced);

        let cipher = PlayerCipher {
            player_id: "disk1234".to_string(),
            signature_timestamp: 20799,
            prepared_script: prepared,
            is_sliced: true,
            fetched_at: Instant::now(),
        };

        let dir = std::env::temp_dir().join(format!(
            "ytm-cipher-cache-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("player_cipher.json");
        save_disk_cached_cipher_to_path(&path, &cipher).expect("save disk cache");

        let loaded = load_disk_cached_cipher_from_path(&path)
            .await
            .expect("load disk cache");
        assert_eq!(loaded.player_id, "disk1234");
        assert_eq!(loaded.signature_timestamp, 20799);
        assert!(loaded.is_sliced);

        // Multiple rapid decipher calls reuse the persistent warm boa_engine Context.
        for n_in in ["alpha12345", "beta67890", "gammaABCDE"] {
            let out = decipher_stream_url(
                &loaded,
                CipherInput {
                    url: format!("https://rr1.googlevideo.com/videoplayback?n={n_in}"),
                    sp: "sig".into(),
                    s: "12345678".into(),
                },
            )
            .await
            .expect("warm decipher");
            let expected_n: String = n_in.chars().rev().collect();
            assert!(out.contains(&format!("n={expected_n}")), "got {out}");
            assert!(out.contains("sig=654321"), "got {out}");
        }

        // Corrupt JSON must be ignored gracefully.
        fs::write(&path, "{not valid json").expect("write corrupt");
        assert!(load_disk_cached_cipher_from_path(&path).await.is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}

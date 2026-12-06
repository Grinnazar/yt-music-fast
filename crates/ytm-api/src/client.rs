use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue, CONTENT_TYPE, COOKIE, ORIGIN, REFERER, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::sync::{Mutex as AsyncMutex, Notify, RwLock};
use tracing::{debug, info, warn};
use ytm_core::{AudioQuality, AudioStreamInfo, SessionData, YtmError};

use crate::auth::{self, YTM_ORIGIN};
use crate::cipher::{self, PlayerCipher, PLAYER_CIPHER_MIN_REFRESH_AGE, PLAYER_CIPHER_TTL};

pub const YTM_API_BASE: &str = "https://music.youtube.com/youtubei/v1";
pub const YT_API_BASE: &str = "https://www.youtube.com/youtubei/v1";
pub const LRCLIB_API_BASE: &str = "https://lrclib.net/api";
pub const LRCLIB_USER_AGENT: &str = "yt-music-fast/0.1 (https://github.com/yt-music-fast)";

const VISITOR_DATA_TTL: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WebRemixClientConfig {
    pub client_name: String,
    pub client_version: String,
    pub client_id: String,
    pub user_agent: String,
}

impl Default for WebRemixClientConfig {
    fn default() -> Self {
        Self {
            client_name: "WEB_REMIX".to_string(),
            client_version: "1.20260707.12.00".to_string(),
            client_id: "67".to_string(),
            user_agent: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36".to_string(),
        }
    }
}

impl WebRemixClientConfig {
    pub fn tvhtml5() -> Self {
        Self {
            client_name: "TVHTML5".to_string(),
            client_version: "5.20251105".to_string(),
            client_id: "7".to_string(),
            user_agent: "Mozilla/5.0 (SMART-TV; LINUX; Tizen 6.0) AppleWebKit/537.36 (KHTML, like Gecko) 76.0.3809.146/6.0 TV Safari/537.36".to_string(),
        }
    }

    pub fn web_creator() -> Self {
        Self {
            client_name: "WEB_CREATOR".to_string(),
            client_version: "1.20260707.00.00".to_string(),
            client_id: "62".to_string(),
            user_agent: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayerClientProfile {
    pub client_name: String,
    pub client_version: String,
    pub client_id: String,
    pub user_agent: String,
    pub device_make: Option<String>,
    pub device_model: Option<String>,
    pub os_name: Option<String>,
    pub os_version: Option<String>,
    pub android_sdk_version: Option<u32>,
}

impl Default for PlayerClientProfile {
    fn default() -> Self {
        Self::visionos()
    }
}

impl PlayerClientProfile {
    pub fn visionos() -> Self {
        Self {
            client_name: "VISIONOS".to_string(),
            client_version: "1.02".to_string(),
            client_id: "101".to_string(),
            user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15".to_string(),
            device_make: Some("Apple".to_string()),
            device_model: Some("RealityDevice17,1".to_string()),
            os_name: Some("visionOS".to_string()),
            os_version: Some("26.5.23O471".to_string()),
            android_sdk_version: None,
        }
    }

    pub fn ios() -> Self {
        Self {
            client_name: "IOS".to_string(),
            client_version: "20.10.4".to_string(),
            client_id: "5".to_string(),
            user_agent: "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)".to_string(),
            device_make: Some("Apple".to_string()),
            device_model: Some("iPhone16,2".to_string()),
            os_name: Some("iPhone".to_string()),
            os_version: Some("18.3.2.22D82".to_string()),
            android_sdk_version: None,
        }
    }

    pub fn android_vr() -> Self {
        Self {
            client_name: "ANDROID_VR".to_string(),
            client_version: "1.65.10".to_string(),
            client_id: "28".to_string(),
            user_agent: "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip".to_string(),
            device_make: Some("Oculus".to_string()),
            device_model: Some("Quest 3".to_string()),
            os_name: Some("Android".to_string()),
            os_version: Some("12L".to_string()),
            android_sdk_version: Some(32),
        }
    }

    pub fn android_music() -> Self {
        Self {
            client_name: "ANDROID_MUSIC".to_string(),
            client_version: "8.10.52".to_string(),
            client_id: "21".to_string(),
            user_agent: "com.google.android.apps.youtube.music/8.10.52 (Linux; U; Android 14) gzip".to_string(),
            device_make: None,
            device_model: None,
            os_name: Some("Android".to_string()),
            os_version: Some("14".to_string()),
            android_sdk_version: Some(34),
        }
    }

    pub fn build_context_client(&self, hl: &str, gl: &str, visitor_data: Option<&str>) -> Value {
        let mut obj = Map::new();
        obj.insert("clientName".into(), json!(self.client_name));
        obj.insert("clientVersion".into(), json!(self.client_version));
        obj.insert("hl".into(), json!(hl));
        obj.insert("gl".into(), json!(gl));
        if let Some(ref v) = self.device_make {
            obj.insert("deviceMake".into(), json!(v));
        }
        if let Some(ref v) = self.device_model {
            obj.insert("deviceModel".into(), json!(v));
        }
        if let Some(ref v) = self.os_name {
            obj.insert("osName".into(), json!(v));
        }
        if let Some(ref v) = self.os_version {
            obj.insert("osVersion".into(), json!(v));
        }
        if let Some(v) = self.android_sdk_version {
            obj.insert("androidSdkVersion".into(), json!(v));
        }
        if let Some(vd) = visitor_data {
            if !vd.is_empty() {
                obj.insert("visitorData".into(), json!(vd));
            }
        }
        Value::Object(obj)
    }
}

/// Optional runtime override loaded from `<config_dir>/clients.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ClientsConfig {
    pub hl: String,
    pub gl: String,
    pub web_remix: WebRemixClientConfig,
    pub tvhtml5: WebRemixClientConfig,
    pub web_creator: WebRemixClientConfig,
    pub visionos: PlayerClientProfile,
    pub ios: PlayerClientProfile,
    pub android_vr: PlayerClientProfile,
    pub android_music: PlayerClientProfile,
}

impl Default for ClientsConfig {
    fn default() -> Self {
        Self {
            hl: "en".to_string(),
            gl: "US".to_string(),
            web_remix: WebRemixClientConfig::default(),
            tvhtml5: WebRemixClientConfig::tvhtml5(),
            web_creator: WebRemixClientConfig::web_creator(),
            visionos: PlayerClientProfile::visionos(),
            ios: PlayerClientProfile::ios(),
            android_vr: PlayerClientProfile::android_vr(),
            android_music: PlayerClientProfile::android_music(),
        }
    }
}

impl ClientsConfig {
    pub fn load_with_optional_override() -> Self {
        let Ok(dir) = auth::config_dir() else {
            return Self::default();
        };
        let path = dir.join("clients.json");
        match fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<Self>(&raw) {
                Ok(cfg) => {
                    debug!(path = %path.display(), "loaded custom clients.json override");
                    cfg
                }
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "invalid clients.json; using defaults");
                    Self::default()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(err) => {
                warn!(path = %path.display(), error = %err, "could not read clients.json; using defaults");
                Self::default()
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct CachedVisitorData {
    pub value: String,
    pub fetched_at: Instant,
    pub verified_for_playback: bool,
}

#[derive(Debug, Clone)]
pub struct CachedStream {
    pub info: AudioStreamInfo,
    pub expires_at: Instant,
}

#[derive(Debug)]
pub struct InnerClient {
    pub http: reqwest::Client,
    pub clients: ClientsConfig,
    pub audio_quality: AtomicU8,
    pub session: RwLock<Option<SessionData>>,
    pub visitor_data: RwLock<Option<CachedVisitorData>>,
    pub stream_cache: RwLock<HashMap<String, CachedStream>>,
    pub in_flight_resolves: StdMutex<HashMap<String, Arc<Notify>>>,
    pub player_cipher: RwLock<Option<PlayerCipher>>,
    pub player_cipher_fetch_lock: AsyncMutex<()>,
    pub verified_web_clients: RwLock<HashSet<String>>,
    pub preferred_auth_client: RwLock<Option<String>>,
    pub preferred_guest_client: RwLock<Option<String>>,
}

impl InnerClient {
    pub fn new() -> Result<Arc<Self>, YtmError> {
        let http = reqwest::Client::builder()
            .gzip(true)
            .tcp_nodelay(true)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .pool_idle_timeout(Duration::from_secs(90))
            .build()
            .map_err(|e| YtmError::Network(format!("failed to build HTTP client: {e}")))?;

        let clients = ClientsConfig::load_with_optional_override();

        Ok(Arc::new(Self {
            http,
            clients,
            audio_quality: AtomicU8::new(AudioQuality::Auto.to_u8()),
            session: RwLock::new(None),
            visitor_data: RwLock::new(None),
            stream_cache: RwLock::new(HashMap::new()),
            in_flight_resolves: StdMutex::new(HashMap::new()),
            player_cipher: RwLock::new(None),
            player_cipher_fetch_lock: AsyncMutex::new(()),
            verified_web_clients: RwLock::new(HashSet::new()),
            preferred_auth_client: RwLock::new(None),
            preferred_guest_client: RwLock::new(None),
        }))
    }

    /// Returns the currently configured streaming audio quality preference.
    pub fn audio_quality(&self) -> AudioQuality {
        AudioQuality::from_u8(self.audio_quality.load(Ordering::Relaxed))
    }

    /// Updates the streaming audio quality preference used by future stream resolutions.
    pub fn set_audio_quality(&self, quality: AudioQuality) {
        self.audio_quality.store(quality.to_u8(), Ordering::Relaxed);
    }

    /// Clears cached stream URLs, strategy preferences, and web-client verification flags when the active session changes.
    pub async fn invalidate_session_caches(&self) {
        self.stream_cache.write().await.clear();
        self.verified_web_clients.write().await.clear();
        *self.preferred_auth_client.write().await = None;
        *self.preferred_guest_client.write().await = None;
    }

    pub async fn preferred_player_client(&self, authenticated: bool) -> Option<String> {
        if authenticated {
            self.preferred_auth_client.read().await.clone()
        } else {
            self.preferred_guest_client.read().await.clone()
        }
    }

    pub async fn set_preferred_player_client(&self, authenticated: bool, client_name: &str) {
        if authenticated {
            *self.preferred_auth_client.write().await = Some(client_name.to_string());
        } else {
            *self.preferred_guest_client.write().await = Some(client_name.to_string());
        }
    }

    pub async fn clear_preferred_player_client(&self, authenticated: bool, client_name: &str) {
        let lock = if authenticated {
            &self.preferred_auth_client
        } else {
            &self.preferred_guest_client
        };
        let mut guard = lock.write().await;
        if guard.as_deref() == Some(client_name) {
            *guard = None;
        }
    }

    /// Returns a cached YouTube web player cipher (`base.js` slice + `signatureTimestamp`),
    /// checking memory cache first, then disk cache, and finally downloading/preparing fresh `base.js`.
    pub async fn get_player_cipher(&self, force_refresh: bool) -> Result<PlayerCipher, YtmError> {
        {
            let guard = self.player_cipher.read().await;
            if let Some(ref cached) = *guard {
                let age = cached.fetched_at.elapsed();
                let fresh_enough = if force_refresh {
                    age < PLAYER_CIPHER_MIN_REFRESH_AGE
                } else {
                    age < PLAYER_CIPHER_TTL
                };
                if fresh_enough {
                    return Ok(cached.clone());
                }
            }
        }

        let _fetch_guard = self.player_cipher_fetch_lock.lock().await;
        // Double-check after acquiring lock so concurrent loads share a single load/download.
        let existing = {
            let guard = self.player_cipher.read().await;
            if let Some(ref cached) = *guard {
                let age = cached.fetched_at.elapsed();
                let fresh_enough = if force_refresh {
                    age < PLAYER_CIPHER_MIN_REFRESH_AGE
                } else {
                    age < PLAYER_CIPHER_TTL
                };
                if fresh_enough {
                    return Ok(cached.clone());
                }
            }
            guard.clone()
        };

        // Fast disk-cache hit on cold start (skips 3 MB base.js download & regex slicing!).
        if !force_refresh && existing.is_none() {
            if let Some(disk_cipher) = cipher::load_disk_cached_cipher().await {
                let mut guard = self.player_cipher.write().await;
                *guard = Some(disk_cipher.clone());
                return Ok(disk_cipher);
            }
        }

        let fetched =
            cipher::fetch_player_cipher_with_existing(&self.http, existing.as_ref()).await?;
        let mut guard = self.player_cipher.write().await;
        *guard = Some(fetched.clone());
        Ok(fetched)
    }

    /// Proactively warms playback dependencies in the background at app startup:
    /// 1. Loads any fresh disk-cached cipher slice immediately into memory & warm JS runtime (~15ms).
    /// 2. Checks `iframe_api` (~1 KiB) in the background; downloads `base.js` only if missing or rotated.
    /// 3. Pre-warms `visitorData` if no saved authenticated session exists.
    pub async fn warmup_playback(&self) {
        let t0 = Instant::now();
        // Step 1: Load disk cache immediately (zero network) so instant clicks after launch are fast.
        let disk_loaded = {
            let has_mem = self.player_cipher.read().await.is_some();
            if has_mem {
                None
            } else if let Some(disk) = cipher::load_disk_cached_cipher().await {
                let mut guard = self.player_cipher.write().await;
                if guard.is_none() {
                    *guard = Some(disk.clone());
                }
                Some(disk)
            } else {
                None
            }
        };

        // Step 2: Check `iframe_api` (and download base.js only if rotated or cache missed).
        let cipher_res = {
            let _fetch_guard = self.player_cipher_fetch_lock.lock().await;
            let current = self.player_cipher.read().await.clone().or(disk_loaded);
            match cipher::fetch_player_cipher_with_existing(&self.http, current.as_ref()).await {
                Ok(fresh) => {
                    let mut guard = self.player_cipher.write().await;
                    *guard = Some(fresh);
                    Ok(())
                }
                Err(err) => Err(err),
            }
        };

        if let Err(err) = cipher_res {
            debug!(error = %err, "background player cipher warmup failed (will retry on play)");
        }

        // Step 3: If running unauthenticated (no session loaded), warm visitorData as well.
        if self.session.read().await.is_none() {
            if let Err(err) = self.get_visitor_data(false).await {
                debug!(error = %err, "background visitorData warmup failed");
            }
        }

        info!(
            warmup_ms = t0.elapsed().as_millis() as u64,
            "background playback warmup completed"
        );
    }

    pub async fn is_web_client_verified(&self, client_name: &str) -> bool {
        self.verified_web_clients.read().await.contains(client_name)
    }

    pub async fn mark_web_client_verified(&self, client_name: &str) {
        self.verified_web_clients
            .write()
            .await
            .insert(client_name.to_string());
    }

    pub async fn clear_web_client_verified(&self, client_name: &str) {
        self.verified_web_clients.write().await.remove(client_name);
    }

    /// Returns cached `visitorData` or fetches a fresh one from YouTube `/visitor_id`.
    pub async fn get_visitor_data(&self, force_refresh: bool) -> Result<String, YtmError> {
        if !force_refresh {
            let guard = self.visitor_data.read().await;
            if let Some(ref cached) = *guard {
                if cached.fetched_at.elapsed() < VISITOR_DATA_TTL && !cached.value.is_empty() {
                    return Ok(cached.value.clone());
                }
            }
        }

        let profile = &self.clients.visionos;
        let url = format!("{YT_API_BASE}/visitor_id?prettyPrint=false");

        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(USER_AGENT, header_val(&profile.user_agent)?);
        headers.insert(
            HeaderName::from_static("x-youtube-client-name"),
            header_val(&profile.client_id)?,
        );
        headers.insert(
            HeaderName::from_static("x-youtube-client-version"),
            header_val(&profile.client_version)?,
        );

        let body = json!({
            "context": {
                "client": profile.build_context_client(&self.clients.hl, &self.clients.gl, None)
            }
        });

        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .json(&body)
            .send()
            .await
            .map_err(|e| YtmError::Network(format!("visitor_id request failed: {e}")))?;

        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| YtmError::Network(format!("visitor_id response read failed: {e}")))?;

        if !status.is_success() {
            return Err(YtmError::Http {
                status: status.as_u16(),
                message: truncate_msg(&text),
            });
        }

        let json: Value = serde_json::from_str(&text)
            .map_err(|e| YtmError::Parse(format!("visitor_id JSON parse failed: {e}")))?;

        let vd = json
            .pointer("/responseContext/visitorData")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| YtmError::Api("visitor_id response missing visitorData".into()))?
            .to_string();

        let mut guard = self.visitor_data.write().await;
        *guard = Some(CachedVisitorData {
            value: vd.clone(),
            fetched_at: Instant::now(),
            verified_for_playback: false,
        });

        Ok(vd)
    }

    pub async fn is_visitor_data_verified(&self, vd: &str) -> bool {
        let guard = self.visitor_data.read().await;
        guard
            .as_ref()
            .is_some_and(|c| c.value == vd && c.verified_for_playback)
    }

    pub async fn mark_visitor_data_verified(&self, vd: &str) {
        let mut guard = self.visitor_data.write().await;
        if let Some(ref mut cached) = *guard {
            if cached.value == vd {
                cached.verified_for_playback = true;
            }
        }
    }

    /// Executes an InnerTube `WEB_REMIX` POST request against `music.youtube.com`.
    pub async fn web_remix_post(
        &self,
        endpoint: &str,
        body_fields: Map<String, Value>,
        require_auth: bool,
    ) -> Result<Value, YtmError> {
        let session = self.session.read().await.clone();
        if require_auth && session.is_none() {
            return Err(YtmError::AuthRequired(format!(
                "sign in required for '{endpoint}'"
            )));
        }
        self.web_client_post(
            YTM_API_BASE,
            YTM_ORIGIN,
            &self.clients.web_remix,
            endpoint,
            body_fields,
            session.as_ref(),
            require_auth,
        )
        .await
    }

    /// Executes an InnerTube `WEB_REMIX` POST using an explicit candidate `SessionData`
    /// (used for verifying credentials before committing them).
    pub async fn web_remix_post_with_session(
        &self,
        endpoint: &str,
        body_fields: Map<String, Value>,
        session: &SessionData,
    ) -> Result<Value, YtmError> {
        self.web_client_post(
            YTM_API_BASE,
            YTM_ORIGIN,
            &self.clients.web_remix,
            endpoint,
            body_fields,
            Some(session),
            true,
        )
        .await
    }

    /// Executes an InnerTube web-family POST request (`WEB_REMIX`, `TVHTML5`, `WEB_CREATOR`, etc.)
    /// with origin-matched `SAPISIDHASH` authentication when a `session` is provided.
    #[allow(clippy::too_many_arguments)]
    pub async fn web_client_post(
        &self,
        base_url: &str,
        origin: &str,
        cfg: &WebRemixClientConfig,
        endpoint: &str,
        mut body_fields: Map<String, Value>,
        session: Option<&SessionData>,
        require_auth: bool,
    ) -> Result<Value, YtmError> {
        let url = format!("{base_url}/{endpoint}?prettyPrint=false");
        let referer = format!("{origin}/");

        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(ORIGIN, header_val(origin)?);
        headers.insert(HeaderName::from_static("x-origin"), header_val(origin)?);
        headers.insert(REFERER, header_val(&referer)?);
        headers.insert(USER_AGENT, header_val(&cfg.user_agent)?);
        headers.insert(
            HeaderName::from_static("x-youtube-client-name"),
            header_val(&cfg.client_id)?,
        );
        headers.insert(
            HeaderName::from_static("x-youtube-client-version"),
            header_val(&cfg.client_version)?,
        );

        let mut client_ctx = Map::new();
        client_ctx.insert("clientName".into(), json!(cfg.client_name));
        client_ctx.insert("clientVersion".into(), json!(cfg.client_version));
        client_ctx.insert("hl".into(), json!(self.clients.hl));
        client_ctx.insert("gl".into(), json!(self.clients.gl));

        if let Some(sess) = session {
            let auth_header = auth::compute_authorization_header_for_origin(&sess.cookie, origin)?;
            headers.insert(COOKIE, header_val(&sess.cookie)?);
            headers.insert(
                HeaderName::from_static("authorization"),
                header_val(&auth_header)?,
            );
            headers.insert(
                HeaderName::from_static("x-goog-authuser"),
                header_val(&sess.auth_user)?,
            );
            if let Some(ref pid) = sess.page_id {
                if !pid.is_empty() {
                    headers.insert(
                        HeaderName::from_static("x-goog-pageid"),
                        header_val(pid)?,
                    );
                }
            }
        } else {
            match self.get_visitor_data(false).await {
                Ok(vd) => {
                    headers.insert(
                        HeaderName::from_static("x-goog-visitor-id"),
                        header_val(&vd)?,
                    );
                    client_ctx.insert("visitorData".into(), json!(vd));
                }
                Err(err) => {
                    warn!(error = %err, client = %cfg.client_name, "failed to fetch visitorData for guest web request");
                }
            }
        }

        body_fields.insert(
            "context".into(),
            json!({
                "client": Value::Object(client_ctx)
            }),
        );

        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .json(&Value::Object(body_fields))
            .send()
            .await
            .map_err(|e| {
                YtmError::Network(format!("{} '{endpoint}' failed: {e}", cfg.client_name))
            })?;

        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| YtmError::Network(format!("failed reading '{endpoint}' response: {e}")))?;

        if !status.is_success() {
            let code = status.as_u16();
            if (code == 401 || code == 403) && require_auth {
                return Err(YtmError::AuthRequired(format!(
                    "HTTP {code} on '{endpoint}'; session may have expired"
                )));
            }
            return Err(YtmError::Http {
                status: code,
                message: truncate_msg(&text),
            });
        }

        let val: Value = serde_json::from_str(&text)
            .map_err(|e| YtmError::Parse(format!("invalid JSON from '{endpoint}': {e}")))?;

        if let Some(err_obj) = val.get("error") {
            let err_code = err_obj.get("code").and_then(Value::as_u64).unwrap_or(0);
            let err_status = err_obj.get("status").and_then(Value::as_str).unwrap_or("");
            let err_msg = err_obj
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown InnerTube error");

            if require_auth
                && (err_code == 401
                    || err_code == 403
                    || err_status.eq_ignore_ascii_case("UNAUTHENTICATED")
                    || err_status.eq_ignore_ascii_case("PERMISSION_DENIED"))
            {
                return Err(YtmError::AuthRequired(err_msg.to_string()));
            }
            return Err(YtmError::Api(format!("{endpoint}: {err_msg}")));
        }

        Ok(val)
    }

    /// Executes a non-web InnerTube POST (for `/player` on `www.youtube.com` or `ANDROID_MUSIC` `/browse` on `music.youtube.com`).
    /// Never sends web cookies, `Origin`, or `Referer`.
    pub async fn native_client_post(
        &self,
        base_url: &str,
        endpoint: &str,
        profile: &PlayerClientProfile,
        visitor_data: Option<&str>,
        mut body_fields: Map<String, Value>,
    ) -> Result<Value, YtmError> {
        let url = format!("{base_url}/{endpoint}?prettyPrint=false");

        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(USER_AGENT, header_val(&profile.user_agent)?);
        headers.insert(
            HeaderName::from_static("x-youtube-client-name"),
            header_val(&profile.client_id)?,
        );
        headers.insert(
            HeaderName::from_static("x-youtube-client-version"),
            header_val(&profile.client_version)?,
        );
        if let Some(vd) = visitor_data {
            if !vd.is_empty() {
                headers.insert(
                    HeaderName::from_static("x-goog-visitor-id"),
                    header_val(vd)?,
                );
            }
        }

        body_fields.insert(
            "context".into(),
            json!({
                "client": profile.build_context_client(&self.clients.hl, &self.clients.gl, visitor_data)
            }),
        );

        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .json(&Value::Object(body_fields))
            .send()
            .await
            .map_err(|e| {
                YtmError::Network(format!(
                    "{} '{endpoint}' request failed: {e}",
                    profile.client_name
                ))
            })?;

        let status = resp.status();
        let text = resp.text().await.map_err(|e| {
            YtmError::Network(format!(
                "{} '{endpoint}' body read failed: {e}",
                profile.client_name
            ))
        })?;

        if !status.is_success() {
            return Err(YtmError::Http {
                status: status.as_u16(),
                message: truncate_msg(&text),
            });
        }

        serde_json::from_str(&text).map_err(|e| {
            YtmError::Parse(format!(
                "{} '{endpoint}' JSON parse failed: {e}",
                profile.client_name
            ))
        })
    }
}

pub fn header_val(s: &str) -> Result<HeaderValue, YtmError> {
    HeaderValue::from_str(s)
        .map_err(|e| YtmError::InvalidAuth(format!("invalid HTTP header value: {e}")))
}

pub fn truncate_msg(s: &str) -> String {
    const MAX: usize = 240;
    let trimmed = s.trim();
    if trimmed.len() <= MAX {
        trimmed.to_string()
    } else {
        let mut end = MAX;
        while !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &trimmed[..end])
    }
}

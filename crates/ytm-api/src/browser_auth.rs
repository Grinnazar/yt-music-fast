use std::collections::HashMap;
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rand::RngCore;
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use sha1::{Digest, Sha1};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tracing::{debug, info, warn};
use ytm_core::{AccountInfo, SessionData, YtmError};

use crate::actions;
use crate::auth;
use crate::client::InnerClient;

const SIGN_IN_URL: &str =
    "https://accounts.google.com/ServiceLogin?service=youtube&uilel=3&passive=true&continue=https%3A%2F%2Fmusic.youtube.com%2F";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const CDP_READY_TIMEOUT: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(900);

/// Browser automation/isolation engine used for one-click temporary-profile sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserEngine {
    ChromiumCdp,
    FlatpakChromiumCdp,
    FirefoxIsolated,
    FlatpakFirefoxIsolated,
}

/// An installed system or Flatpak browser that supports one-click isolated Google sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedBrowser {
    pub id: String,
    pub name: String,
    pub executable: PathBuf,
    pub flatpak_app_id: Option<String>,
    pub engine: BrowserEngine,
}

impl DetectedBrowser {
    pub fn is_firefox(&self) -> bool {
        matches!(
            self.engine,
            BrowserEngine::FirefoxIsolated | BrowserEngine::FlatpakFirefoxIsolated
        )
    }
}

/// Fast, zero-subprocess filesystem detection of installed browsers on Linux & Windows.
pub fn detect_installed_browsers() -> Vec<DetectedBrowser> {
    let mut found = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();

    #[cfg(target_os = "linux")]
    detect_linux_browsers(&mut found, &mut seen_ids);

    #[cfg(target_os = "windows")]
    detect_windows_browsers(&mut found, &mut seen_ids);

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let _ = &mut seen_ids;

    found
}

#[cfg(target_os = "linux")]
fn detect_linux_browsers(
    out: &mut Vec<DetectedBrowser>,
    seen_ids: &mut std::collections::HashSet<String>,
) {
    let native_candidates: &[(&str, &str, &[&str], BrowserEngine)] = &[
        (
            "chrome",
            "Google Chrome",
            &["google-chrome-stable", "google-chrome"],
            BrowserEngine::ChromiumCdp,
        ),
        (
            "edge",
            "Microsoft Edge",
            &["microsoft-edge-stable", "microsoft-edge"],
            BrowserEngine::ChromiumCdp,
        ),
        (
            "firefox",
            "Firefox",
            &["firefox"],
            BrowserEngine::FirefoxIsolated,
        ),
        (
            "brave",
            "Brave",
            &["brave-browser", "brave"],
            BrowserEngine::ChromiumCdp,
        ),
        (
            "chromium",
            "Chromium",
            &["chromium", "chromium-browser"],
            BrowserEngine::ChromiumCdp,
        ),
        (
            "vivaldi",
            "Vivaldi",
            &["vivaldi-stable", "vivaldi"],
            BrowserEngine::ChromiumCdp,
        ),
    ];

    for (id, name, bins, engine) in native_candidates {
        if let Some(exe) = bins.iter().find_map(|b| find_in_path(b)) {
            if seen_ids.insert((*id).to_string()) {
                out.push(DetectedBrowser {
                    id: (*id).to_string(),
                    name: (*name).to_string(),
                    executable: exe,
                    flatpak_app_id: None,
                    engine: *engine,
                });
            }
        }
    }

    if let Some(flatpak_bin) = find_in_path("flatpak") {
        let flatpak_candidates: &[(&str, &str, &str, BrowserEngine)] = &[
            (
                "chrome",
                "Google Chrome",
                "com.google.Chrome",
                BrowserEngine::FlatpakChromiumCdp,
            ),
            (
                "edge",
                "Microsoft Edge",
                "com.microsoft.Edge",
                BrowserEngine::FlatpakChromiumCdp,
            ),
            (
                "firefox",
                "Firefox",
                "org.mozilla.firefox",
                BrowserEngine::FlatpakFirefoxIsolated,
            ),
            (
                "brave",
                "Brave",
                "com.brave.Browser",
                BrowserEngine::FlatpakChromiumCdp,
            ),
            (
                "chromium",
                "Chromium",
                "org.chromium.Chromium",
                BrowserEngine::FlatpakChromiumCdp,
            ),
        ];

        for (id, name, app_id, engine) in flatpak_candidates {
            if !seen_ids.contains(*id) && flatpak_app_installed(app_id) {
                seen_ids.insert((*id).to_string());
                out.push(DetectedBrowser {
                    id: (*id).to_string(),
                    name: (*name).to_string(),
                    executable: flatpak_bin.clone(),
                    flatpak_app_id: Some((*app_id).to_string()),
                    engine: *engine,
                });
            }
        }
    }

    // Order nicely: Chrome -> Edge -> Firefox -> Brave -> Chromium -> Vivaldi
    let rank = |id: &str| match id {
        "chrome" => 0,
        "edge" => 1,
        "firefox" => 2,
        "brave" => 3,
        "chromium" => 4,
        "vivaldi" => 5,
        _ => 10,
    };
    out.sort_by_key(|b| rank(&b.id));
}

#[cfg(target_os = "linux")]
fn flatpak_app_installed(app_id: &str) -> bool {
    let sys_path = Path::new("/var/lib/flatpak/app")
        .join(app_id)
        .join("current");
    if sys_path.exists() {
        return true;
    }
    if let Ok(home) = std::env::var("HOME") {
        let user_path = Path::new(&home)
            .join(".local/share/flatpak/app")
            .join(app_id)
            .join("current");
        if user_path.exists() {
            return true;
        }
    }
    false
}

#[cfg(target_os = "windows")]
fn detect_windows_browsers(
    out: &mut Vec<DetectedBrowser>,
    seen_ids: &mut std::collections::HashSet<String>,
) {
    let mut roots: Vec<PathBuf> = Vec::new();
    for env_key in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
        if let Ok(val) = std::env::var(env_key) {
            if !val.is_empty() {
                roots.push(PathBuf::from(val));
            }
        }
    }

    let candidates: &[(&str, &str, &str, &str, BrowserEngine)] = &[
        (
            "chrome",
            "Google Chrome",
            r"Google\Chrome\Application\chrome.exe",
            "chrome.exe",
            BrowserEngine::ChromiumCdp,
        ),
        (
            "edge",
            "Microsoft Edge",
            r"Microsoft\Edge\Application\msedge.exe",
            "msedge.exe",
            BrowserEngine::ChromiumCdp,
        ),
        (
            "firefox",
            "Firefox",
            r"Mozilla Firefox\firefox.exe",
            "firefox.exe",
            BrowserEngine::FirefoxIsolated,
        ),
        (
            "brave",
            "Brave",
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
            "brave.exe",
            BrowserEngine::ChromiumCdp,
        ),
        (
            "vivaldi",
            "Vivaldi",
            r"Vivaldi\Application\vivaldi.exe",
            "vivaldi.exe",
            BrowserEngine::ChromiumCdp,
        ),
        (
            "chromium",
            "Chromium",
            r"Chromium\Application\chrome.exe",
            "chromium.exe",
            BrowserEngine::ChromiumCdp,
        ),
    ];

    for (id, name, rel_path, bin_name, engine) in candidates {
        let exe = roots
            .iter()
            .map(|r| r.join(rel_path))
            .find(|p| p.is_file())
            .or_else(|| find_in_path(bin_name));

        if let Some(exe) = exe {
            if seen_ids.insert((*id).to_string()) {
                out.push(DetectedBrowser {
                    id: (*id).to_string(),
                    name: (*name).to_string(),
                    executable: exe,
                    flatpak_app_id: None,
                    engine: *engine,
                });
            }
        }
    }
}

fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Runs the interactive one-click browser sign-in flow inside a completely isolated temporary
/// profile directory (never accessing the user's real browser profiles), verifies the session
/// against `account/account_menu`, closes the popup browser, deletes the temporary profile,
/// and saves `session.json`.
pub async fn sign_in_with_browser(
    inner: &InnerClient,
    browser: &DetectedBrowser,
    cancel: Arc<AtomicBool>,
) -> Result<AccountInfo, YtmError> {
    let profile = TempProfileGuard::create()?;
    info!(
        browser = %browser.name,
        engine = ?browser.engine,
        "starting temporary-profile browser sign-in"
    );

    let session_result = match browser.engine {
        BrowserEngine::ChromiumCdp | BrowserEngine::FlatpakChromiumCdp => {
            run_chromium_cdp_login(inner, browser, profile.path(), cancel).await
        }
        BrowserEngine::FirefoxIsolated | BrowserEngine::FlatpakFirefoxIsolated => {
            run_firefox_isolated_login(inner, browser, profile.path(), cancel).await
        }
    };

    let (mut session, account) = session_result?;
    session.account = Some(account.clone());
    auth::save_session_to_disk(&session)?;

    let mut guard = inner.session.write().await;
    *guard = Some(session);
    drop(guard);
    inner.invalidate_session_caches().await;

    info!(account = %account.name, "browser sign-in completed and persisted");
    Ok(account)
}

/// RAII temporary directory guard (`0o700` on Unix) that always removes itself on drop.
struct TempProfileGuard {
    dir: PathBuf,
}

impl TempProfileGuard {
    fn create() -> Result<Self, YtmError> {
        let mut nonce = [0u8; 8];
        rand::rng().fill_bytes(&mut nonce);
        let dir = std::env::temp_dir().join(format!(
            "yt-music-fast-login-{}-{}",
            std::process::id(),
            hex::encode(nonce)
        ));
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self { dir })
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for TempProfileGuard {
    fn drop(&mut self) {
        // Retry briefly on Windows in case the browser releases file locks ~100-300ms after exit.
        for attempt in 0..5 {
            match fs::remove_dir_all(&self.dir) {
                Ok(()) => return,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
                Err(err) => {
                    if attempt == 4 {
                        warn!(path = %self.dir.display(), error = %err, "failed to remove temp login profile dir");
                    } else {
                        std::thread::sleep(Duration::from_millis(120));
                    }
                }
            }
        }
    }
}

/// RAII child process guard that kills & reaps the browser process if dropped early.
struct ChildGuard {
    child: Child,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child }
    }

    fn has_exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    fn wait_briefly_or_kill(&mut self, grace: Duration) {
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            if self.has_exited() {
                return;
            }
            std::thread::sleep(Duration::from_millis(60));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.has_exited() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

// ============================================================================
// Engine 1: Chromium / Chrome / Edge / Brave via Loopback CDP
// ============================================================================

async fn run_chromium_cdp_login(
    inner: &InnerClient,
    browser: &DetectedBrowser,
    temp_dir: &Path,
    cancel: Arc<AtomicBool>,
) -> Result<(SessionData, AccountInfo), YtmError> {
    let port = pick_free_loopback_port()?;
    let mut cmd = Command::new(&browser.executable);

    if let Some(app_id) = &browser.flatpak_app_id {
        cmd.arg("run")
            .arg(format!("--filesystem={}", temp_dir.display()))
            .arg(app_id);
    }

    cmd.arg(format!("--user-data-dir={}", temp_dir.display()))
        .arg(format!("--remote-debugging-port={port}"))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-blink-features=AutomationControlled")
        .arg("--window-size=520,740")
        .arg(format!("--app={SIGN_IN_URL}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let child = cmd.spawn().map_err(|err| {
        YtmError::Io(format!(
            "Could not launch {} for sign-in: {err}",
            browser.name
        ))
    })?;
    let mut guard = ChildGuard::new(child);

    // Wait for Chrome/Edge CDP loopback endpoint to become reachable.
    let ws_url = wait_for_cdp_ws_url(&inner.http, port, &mut guard, &cancel).await?;
    let mut cdp = CdpClient::connect(&ws_url).await?;

    let deadline = Instant::now() + LOGIN_TIMEOUT;
    let mut last_cookie_fingerprint = String::new();

    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            let _ = cdp.browser_close().await;
            guard.wait_briefly_or_kill(Duration::from_millis(800));
            return Err(YtmError::InvalidAuth("Sign-in cancelled.".into()));
        }

        if guard.has_exited() {
            return Err(YtmError::InvalidAuth(format!(
                "The {} sign-in window was closed before login finished. Try again or choose another browser.",
                browser.name
            )));
        }

        match cdp.get_cookies().await {
            Ok(cookies) => {
                if let Some(cookie_header) = build_ytm_cookie_header(&cookies) {
                    if has_required_auth_cookies(&cookie_header)
                        && cookie_header != last_cookie_fingerprint
                    {
                        last_cookie_fingerprint = cookie_header.clone();
                        let session = SessionData {
                            cookie: cookie_header,
                            auth_user: "0".to_string(),
                            page_id: None,
                            account: None,
                        };
                        match actions::verify_account_menu(inner, &session).await {
                            Ok(account) => {
                                let _ = cdp.browser_close().await;
                                guard.wait_briefly_or_kill(Duration::from_millis(1200));
                                return Ok((session, account));
                            }
                            Err(err) => {
                                debug!(error = %err, "candidate CDP cookies not verified yet");
                            }
                        }
                    }
                }
            }
            Err(err) => {
                if guard.has_exited() {
                    return Err(YtmError::InvalidAuth(format!(
                        "The {} sign-in window was closed before login finished.",
                        browser.name
                    )));
                }
                debug!(error = %err, "CDP cookie poll interrupted; retrying");
                if let Ok(reconnected) = CdpClient::connect(&ws_url).await {
                    cdp = reconnected;
                }
            }
        }

        sleep_cancelable(POLL_INTERVAL, &cancel).await;
    }

    let _ = cdp.browser_close().await;
    guard.wait_briefly_or_kill(Duration::from_millis(800));
    Err(YtmError::InvalidAuth(
        "Timed out waiting for Google sign-in (5 minutes). Please try again.".into(),
    ))
}

#[derive(Debug, Deserialize)]
struct CdpVersionResponse {
    #[serde(rename = "webSocketDebuggerUrl")]
    web_socket_debugger_url: String,
}

async fn wait_for_cdp_ws_url(
    http: &reqwest::Client,
    port: u16,
    guard: &mut ChildGuard,
    cancel: &AtomicBool,
) -> Result<String, YtmError> {
    let url = format!("http://127.0.0.1:{port}/json/version");
    let deadline = Instant::now() + CDP_READY_TIMEOUT;

    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return Err(YtmError::InvalidAuth("Sign-in cancelled.".into()));
        }
        if guard.has_exited() {
            return Err(YtmError::InvalidAuth(
                "Browser exited immediately before sign-in could start. Try Firefox or manual paste."
                    .into(),
            ));
        }

        if let Ok(resp) = http
            .get(&url)
            .timeout(Duration::from_secs(2))
            .send()
            .await
        {
            if let Ok(ver) = resp.json::<CdpVersionResponse>().await {
                if !ver.web_socket_debugger_url.is_empty() {
                    return Ok(ver.web_socket_debugger_url);
                }
            }
        }

        sleep_cancelable(Duration::from_millis(250), cancel).await;
    }

    Err(YtmError::Network(
        "Timed out connecting to the temporary browser login window. Try Firefox or manual paste."
            .into(),
    ))
}

// ============================================================================
// Engine 2: Isolated Firefox Profile (Zero Automation Flags!)
// ============================================================================

async fn run_firefox_isolated_login(
    inner: &InnerClient,
    browser: &DetectedBrowser,
    temp_dir: &Path,
    cancel: Arc<AtomicBool>,
) -> Result<(SessionData, AccountInfo), YtmError> {
    let user_js = "\
user_pref(\"browser.shell.checkDefaultBrowser\", false);\n\
user_pref(\"toolkit.telemetry.enabled\", false);\n\
user_pref(\"datareporting.policy.dataSubmissionBypassNotification\", true);\n\
user_pref(\"browser.tabs.warnOnClose\", false);\n\
user_pref(\"browser.startup.homepage_override.mstone\", \"ignore\");\n\
";
    fs::write(temp_dir.join("user.js"), user_js)?;

    let mut cmd = Command::new(&browser.executable);
    if let Some(app_id) = &browser.flatpak_app_id {
        cmd.arg("run")
            .arg(format!("--filesystem={}", temp_dir.display()))
            .arg(app_id);
    }

    cmd.arg("--no-remote")
        .arg("--profile")
        .arg(temp_dir)
        .arg("--new-window")
        .arg(SIGN_IN_URL)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let child = cmd.spawn().map_err(|err| {
        YtmError::Io(format!(
            "Could not launch {} for sign-in: {err}",
            browser.name
        ))
    })?;
    let mut guard = ChildGuard::new(child);

    let deadline = Instant::now() + LOGIN_TIMEOUT;
    let mut last_cookie_fingerprint = String::new();
    let snap_dir = temp_dir.join("_snap");

    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            guard.wait_briefly_or_kill(Duration::from_millis(200));
            return Err(YtmError::InvalidAuth("Sign-in cancelled.".into()));
        }

        let exited = guard.has_exited();

        if let Ok(cookies) = read_firefox_temp_cookies(temp_dir, &snap_dir) {
            if let Some(cookie_header) = build_ytm_cookie_header(&cookies) {
                if has_required_auth_cookies(&cookie_header)
                    && cookie_header != last_cookie_fingerprint
                {
                    last_cookie_fingerprint = cookie_header.clone();
                    let session = SessionData {
                        cookie: cookie_header,
                        auth_user: "0".to_string(),
                        page_id: None,
                        account: None,
                    };
                    match actions::verify_account_menu(inner, &session).await {
                        Ok(account) => {
                            guard.wait_briefly_or_kill(Duration::from_millis(200));
                            return Ok((session, account));
                        }
                        Err(err) => {
                            debug!(error = %err, "candidate Firefox cookies not verified yet");
                        }
                    }
                }
            }
        }

        if exited {
            return Err(YtmError::InvalidAuth(
                "The Firefox sign-in window was closed before login finished. Try again or choose another browser."
                    .into(),
            ));
        }

        sleep_cancelable(POLL_INTERVAL, &cancel).await;
    }

    guard.wait_briefly_or_kill(Duration::from_millis(200));
    Err(YtmError::InvalidAuth(
        "Timed out waiting for Google sign-in (5 minutes). Please try again.".into(),
    ))
}

fn read_firefox_temp_cookies(
    profile_dir: &Path,
    snap_dir: &Path,
) -> Result<Vec<CookieRecord>, YtmError> {
    let db_src = profile_dir.join("cookies.sqlite");
    if !db_src.exists() {
        return Ok(Vec::new());
    }

    let _ = fs::remove_dir_all(snap_dir);
    fs::create_dir_all(snap_dir)?;

    let db_dst = snap_dir.join("cookies.sqlite");
    fs::copy(&db_src, &db_dst)?;
    for suffix in ["cookies.sqlite-wal", "cookies.sqlite-shm"] {
        let src = profile_dir.join(suffix);
        if src.exists() {
            let _ = fs::copy(&src, snap_dir.join(suffix));
        }
    }

    let conn = Connection::open_with_flags(
        &db_dst,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| YtmError::Io(format!("failed to read temp Firefox cookies DB: {e}")))?;

    let mut stmt = conn
        .prepare(
            "SELECT host, name, value, expiry FROM moz_cookies \
             WHERE host IN ('music.youtube.com', '.youtube.com', 'youtube.com')",
        )
        .map_err(|e| YtmError::Parse(format!("failed to query temp moz_cookies: {e}")))?;

    let rows = stmt
        .query_map([], |row| {
            Ok(CookieRecord {
                domain: row.get::<_, String>(0)?,
                name: row.get::<_, String>(1)?,
                value: row.get::<_, String>(2)?,
                expires: row.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
            })
        })
        .map_err(|e| YtmError::Parse(format!("failed reading temp moz_cookies rows: {e}")))?;

    let mut cookies = Vec::new();
    for r in rows.flatten() {
        cookies.push(r);
    }
    Ok(cookies)
}

// ============================================================================
// Cookie Filtering & Verification Helpers
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct CookieRecord {
    pub domain: String,
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub expires: f64,
}

/// Filters cookies matching `music.youtube.com`, preferring exact host over `.youtube.com`,
/// skipping expired cookies, and returns a clean `Cookie` header string.
pub(crate) fn build_ytm_cookie_header(cookies: &[CookieRecord]) -> Option<String> {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);

    // Map name -> (specificity, value)
    let mut best: HashMap<&str, (u8, &str)> = HashMap::new();
    for c in cookies {
        let domain = c.domain.trim().to_ascii_lowercase();
        let specificity = if domain == "music.youtube.com" || domain == ".music.youtube.com" {
            2
        } else if domain == ".youtube.com" || domain == "youtube.com" {
            1
        } else {
            continue;
        };

        // `expires <= 0.0` means session cookie (valid). Positive expiry in the past is ignored.
        if c.expires > 0.0 && c.expires < now_secs {
            continue;
        }

        let name = c.name.trim();
        let value = c.value.trim();
        if name.is_empty()
            || value.is_empty()
            || name.contains(['\r', '\n', ';', '='])
            || value.contains(['\r', '\n', ';'])
        {
            continue;
        }

        match best.get(name) {
            Some(&(existing_spec, _)) if existing_spec > specificity => {}
            _ => {
                best.insert(name, (specificity, value));
            }
        }
    }

    if best.is_empty() {
        return None;
    }

    // Stable alphabetical order so cookie fingerprinting is deterministic across polls.
    let mut entries: Vec<(&str, &str)> = best.into_iter().map(|(k, (_, v))| (k, v)).collect();
    entries.sort_unstable_by_key(|(k, _)| *k);

    Some(
        entries
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

pub(crate) fn has_required_auth_cookies(cookie_header: &str) -> bool {
    let has_sapisid = auth::extract_cookie_value(cookie_header, "__Secure-3PAPISID").is_some()
        || auth::extract_cookie_value(cookie_header, "SAPISID").is_some();
    let has_sid = auth::extract_cookie_value(cookie_header, "__Secure-3PSID").is_some()
        || auth::extract_cookie_value(cookie_header, "__Secure-1PSID").is_some()
        || auth::extract_cookie_value(cookie_header, "SID").is_some()
        || auth::extract_cookie_value(cookie_header, "LOGIN_INFO").is_some();
    has_sapisid && has_sid
}

fn pick_free_loopback_port() -> Result<u16, YtmError> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| YtmError::Io(format!("failed to bind ephemeral loopback port: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| YtmError::Io(format!("failed to read loopback port: {e}")))?
        .port();
    Ok(port)
}

async fn sleep_cancelable(dur: Duration, cancel: &AtomicBool) {
    let step = Duration::from_millis(120);
    let mut elapsed = Duration::ZERO;
    while elapsed < dur {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let chunk = step.min(dur - elapsed);
        tokio::time::sleep(chunk).await;
        elapsed += chunk;
    }
}

// ============================================================================
// Minimal Pure-Rust RFC 6455 Loopback CDP WebSocket Client (Zero Extra Crates)
// ============================================================================

struct CdpClient {
    stream: BufReader<TcpStream>,
    next_id: u64,
}

impl CdpClient {
    async fn connect(ws_url: &str) -> Result<Self, YtmError> {
        let parsed = url::Url::parse(ws_url)
            .map_err(|e| YtmError::Parse(format!("invalid CDP WebSocket URL: {e}")))?;
        let host = parsed.host_str().unwrap_or("127.0.0.1");
        let port = parsed.port().unwrap_or(80);
        let mut path = parsed.path().to_string();
        if let Some(q) = parsed.query() {
            path.push('?');
            path.push_str(q);
        }

        let mut tcp = TcpStream::connect((host, port))
            .await
            .map_err(|e| YtmError::Network(format!("CDP TCP connect failed: {e}")))?;

        let mut nonce = [0u8; 16];
        rand::rng().fill_bytes(&mut nonce);
        let ws_key = base64_encode(&nonce);

        let handshake = format!(
            "GET {path} HTTP/1.1\r\n\
             Host: {host}:{port}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {ws_key}\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        tcp.write_all(handshake.as_bytes())
            .await
            .map_err(|e| YtmError::Network(format!("CDP handshake write failed: {e}")))?;

        let mut reader = BufReader::new(tcp);
        let mut status_line = String::new();
        reader
            .read_line(&mut status_line)
            .await
            .map_err(|e| YtmError::Network(format!("CDP handshake read failed: {e}")))?;
        if !status_line.contains("101") {
            return Err(YtmError::Network(format!(
                "CDP WebSocket upgrade rejected: {}",
                status_line.trim()
            )));
        }

        let expected_accept = compute_ws_accept(&ws_key);
        let mut saw_valid_accept = false;
        loop {
            let mut line = String::new();
            let n = reader
                .read_line(&mut line)
                .await
                .map_err(|e| YtmError::Network(format!("CDP header read failed: {e}")))?;
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case("sec-websocket-accept")
                    && v.trim() == expected_accept
                {
                    saw_valid_accept = true;
                }
            }
        }
        if !saw_valid_accept {
            return Err(YtmError::Network(
                "CDP WebSocket handshake missing valid Sec-WebSocket-Accept".into(),
            ));
        }

        Ok(Self {
            stream: reader,
            next_id: 1,
        })
    }

    async fn get_cookies(&mut self) -> Result<Vec<CookieRecord>, YtmError> {
        let resp = self.call("Storage.getCookies").await?;
        let cookies_val = resp
            .get("result")
            .and_then(|r| r.get("cookies"))
            .cloned()
            .unwrap_or(serde_json::Value::Array(Vec::new()));
        serde_json::from_value(cookies_val)
            .map_err(|e| YtmError::Parse(format!("failed parsing CDP cookies: {e}")))
    }

    async fn browser_close(&mut self) -> Result<(), YtmError> {
        let _ = tokio::time::timeout(Duration::from_secs(2), self.call("Browser.close")).await;
        Ok(())
    }

    async fn call(&mut self, method: &str) -> Result<serde_json::Value, YtmError> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = serde_json::json!({ "id": id, "method": method }).to_string();
        self.send_frame(0x1, payload.as_bytes()).await?;

        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let text = tokio::time::timeout(remaining, self.read_text_message())
                .await
                .map_err(|_| YtmError::Network(format!("CDP {method} response timed out")))??;

            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                if val.get("id").and_then(|v| v.as_u64()) == Some(id) {
                    return Ok(val);
                }
            }
        }

        Err(YtmError::Network(format!("CDP {method} timed out")))
    }

    async fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), YtmError> {
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | (opcode & 0x0F));

        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if len <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }

        let mut mask = [0u8; 4];
        rand::rng().fill_bytes(&mut mask);
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }

        self.stream
            .get_mut()
            .write_all(&frame)
            .await
            .map_err(|e| YtmError::Network(format!("CDP WS send failed: {e}")))?;
        Ok(())
    }

    async fn read_text_message(&mut self) -> Result<String, YtmError> {
        let mut message = Vec::new();
        loop {
            let mut header = [0u8; 2];
            self.stream
                .read_exact(&mut header)
                .await
                .map_err(|e| YtmError::Network(format!("CDP WS read failed: {e}")))?;

            let fin = (header[0] & 0x80) != 0;
            let opcode = header[0] & 0x0F;
            let masked = (header[1] & 0x80) != 0;
            let mut payload_len = (header[1] & 0x7F) as u64;

            if payload_len == 126 {
                let mut ext = [0u8; 2];
                self.stream
                    .read_exact(&mut ext)
                    .await
                    .map_err(|e| YtmError::Network(format!("CDP WS len16 read failed: {e}")))?;
                payload_len = u16::from_be_bytes(ext) as u64;
            } else if payload_len == 127 {
                let mut ext = [0u8; 8];
                self.stream
                    .read_exact(&mut ext)
                    .await
                    .map_err(|e| YtmError::Network(format!("CDP WS len64 read failed: {e}")))?;
                payload_len = u64::from_be_bytes(ext);
            }

            if payload_len > 16 * 1024 * 1024 {
                return Err(YtmError::Parse("CDP WS frame exceeds 16 MiB limit".into()));
            }

            let mask = if masked {
                let mut m = [0u8; 4];
                self.stream
                    .read_exact(&mut m)
                    .await
                    .map_err(|e| YtmError::Network(format!("CDP WS mask read failed: {e}")))?;
                Some(m)
            } else {
                None
            };

            let mut buf = vec![0u8; payload_len as usize];
            if payload_len > 0 {
                self.stream
                    .read_exact(&mut buf)
                    .await
                    .map_err(|e| YtmError::Network(format!("CDP WS payload read failed: {e}")))?;
            }
            if let Some(m) = mask {
                for (i, b) in buf.iter_mut().enumerate() {
                    *b ^= m[i % 4];
                }
            }

            match opcode {
                0x1 | 0x0 => {
                    message.extend_from_slice(&buf);
                    if fin {
                        return String::from_utf8(message).map_err(|e| {
                            YtmError::Parse(format!("invalid UTF-8 in CDP message: {e}"))
                        });
                    }
                }
                0x8 => {
                    return Err(YtmError::Network("CDP WebSocket closed by browser".into()));
                }
                0x9 => {
                    // Ping -> reply with Pong
                    let _ = self.send_frame(0xA, &buf).await;
                }
                0xA => {
                    // Pong -> ignore
                }
                _ => {}
            }
        }
    }
}

fn compute_ws_accept(ws_key: &str) -> String {
    const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    let mut hasher = Sha1::new();
    hasher.update(ws_key.as_bytes());
    hasher.update(GUID.as_bytes());
    let digest = hasher.finalize();
    base64_encode(&digest)
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6455_websocket_accept_vector() {
        // RFC 6455 Section 1.3 official test vector
        assert_eq!(
            compute_ws_accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn builds_and_prioritizes_ytm_cookie_header() {
        let cookies = vec![
            CookieRecord {
                domain: ".google.com".into(),
                name: "SID".into(),
                value: "wrong_domain".into(),
                expires: 0.0,
            },
            CookieRecord {
                domain: ".youtube.com".into(),
                name: "SAPISID".into(),
                value: "dot_yt".into(),
                expires: 0.0,
            },
            CookieRecord {
                domain: "music.youtube.com".into(),
                name: "SAPISID".into(),
                value: "music_specific".into(),
                expires: 0.0,
            },
            CookieRecord {
                domain: ".youtube.com".into(),
                name: "__Secure-3PSID".into(),
                value: "sid_val".into(),
                expires: 0.0,
            },
            CookieRecord {
                domain: ".youtube.com".into(),
                name: "EXPIRED".into(),
                value: "old".into(),
                expires: 100.0,
            },
        ];

        let header = build_ytm_cookie_header(&cookies).expect("cookie header");
        assert!(header.contains("SAPISID=music_specific"));
        assert!(header.contains("__Secure-3PSID=sid_val"));
        assert!(!header.contains("wrong_domain"));
        assert!(!header.contains("EXPIRED"));
        assert!(has_required_auth_cookies(&header));
    }

    #[test]
    fn requires_both_sapisid_and_sid_for_auth_completion() {
        assert!(!has_required_auth_cookies("VISITOR_INFO1_LIVE=abc; SOCS=123"));
        assert!(!has_required_auth_cookies("SAPISID=only_sapisid"));
        assert!(has_required_auth_cookies("SAPISID=abc; SID=def"));
        assert!(has_required_auth_cookies(
            "__Secure-3PAPISID=abc; __Secure-3PSID=def"
        ));
    }

    #[test]
    fn reads_firefox_sqlite_wal_cookies_while_writer_open() {
        let profile = TempProfileGuard::create().expect("temp dir");
        let db_path = profile.path().join("cookies.sqlite");
        let writer = Connection::open(&db_path).expect("open writer");
        writer
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE moz_cookies (
                     id INTEGER PRIMARY KEY,
                     host TEXT,
                     name TEXT,
                     value TEXT,
                     expiry INTEGER
                 );
                 INSERT INTO moz_cookies (host, name, value, expiry) VALUES
                     ('.youtube.com', 'SAPISID', 'abc123', 0),
                     ('music.youtube.com', '__Secure-3PAPISID', 'xyz789', 0),
                     ('.youtube.com', '__Secure-3PSID', 'sid999', 0),
                     ('.google.com', 'IGNORED', 'nope', 0);",
            )
            .expect("seed moz_cookies");

        // Keep `writer` open so WAL file stays active while snapshotting.
        let snap_dir = profile.path().join("_snap");
        let cookies = read_firefox_temp_cookies(profile.path(), &snap_dir).expect("read cookies");
        let header = build_ytm_cookie_header(&cookies).expect("cookie header");
        assert!(header.contains("SAPISID=abc123"));
        assert!(header.contains("__Secure-3PAPISID=xyz789"));
        assert!(header.contains("__Secure-3PSID=sid999"));
        assert!(!header.contains("IGNORED"));
        assert!(has_required_auth_cookies(&header));
        drop(writer);
    }

    #[tokio::test]
    #[ignore = "launches local browser headlessly to verify real CDP WebSocket handshake, Storage.getCookies, and Browser.close"]
    async fn live_browser_detection_and_cdp_roundtrip() {
        let browsers = detect_installed_browsers();
        println!(
            "Detected browsers: {:?}",
            browsers
                .iter()
                .map(|b| (&b.name, b.engine))
                .collect::<Vec<_>>()
        );
        assert!(!browsers.is_empty(), "expected at least one installed browser");

        if let Some(chrome) = browsers.iter().find(|b| !b.is_firefox()) {
            let profile = TempProfileGuard::create().expect("temp dir");
            let port = pick_free_loopback_port().expect("free port");
            let mut cmd = Command::new(&chrome.executable);
            if let Some(app_id) = &chrome.flatpak_app_id {
                cmd.arg("run")
                    .arg(format!("--filesystem={}", profile.path().display()))
                    .arg(app_id);
            }
            cmd.arg("--headless=new")
                .arg(format!("--user-data-dir={}", profile.path().display()))
                .arg(format!("--remote-debugging-port={port}"))
                .arg("--no-first-run")
                .arg("--no-default-browser-check")
                .arg("https://music.youtube.com/")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());

            let child = cmd.spawn().expect("spawn headless chrome");
            let mut guard = ChildGuard::new(child);
            let cancel = AtomicBool::new(false);
            let http = reqwest::Client::new();
            let ws_url = wait_for_cdp_ws_url(&http, port, &mut guard, &cancel)
                .await
                .expect("wait_for_cdp_ws_url");
            let mut cdp = CdpClient::connect(&ws_url).await.expect("CDP connect");

            // Give the page ~2s to set initial cookies on music.youtube.com
            tokio::time::sleep(Duration::from_secs(2)).await;
            let cookies = cdp.get_cookies().await.expect("Storage.getCookies");
            println!("CDP returned {} cookies", cookies.len());
            assert!(
                !cookies.is_empty(),
                "expected cookies from live music.youtube.com load"
            );

            cdp.browser_close().await.expect("Browser.close");
            guard.wait_briefly_or_kill(Duration::from_secs(2));
        }
    }
}

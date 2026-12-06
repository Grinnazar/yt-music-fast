//! In-app GitHub Releases self-updater with pure-Rust FIPS 180-4 SHA-256 verification.

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;
use tokio::sync::mpsc::UnboundedSender;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO_OWNER: &str = "Grinnazar";
pub const REPO_NAME: &str = "yt-music-fast";
#[allow(dead_code)]
pub const RELEASES_PAGE_URL: &str = "https://github.com/Grinnazar/yt-music-fast/releases";

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub html_url: String,
    pub notes: String,
    pub asset_name: String,
    pub asset_url: String,
    pub asset_size: u64,
    pub checksums_url: Option<String>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum UpdateCheckResult {
    UpToDate { current: String },
    UpdateAvailable(ReleaseInfo),
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum UpdateProgress {
    Downloading {
        downloaded: u64,
        total: Option<u64>,
    },
    Verifying,
    Installing,
    ReadyToRestart,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum InstallUpdateOutcome {
    Relaunched,
    ExternalInstallRequired { release_url: String, reason: String },
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Removes `<current_exe>.old` left over from a previous self-update (primarily on Windows).
pub fn cleanup_old_binary_on_startup() {
    if let Ok(exe) = std::env::current_exe() {
        let old = old_binary_path(&exe);
        if old.exists() {
            if let Err(err) = fs::remove_file(&old) {
                tracing::debug!(path = %old.display(), error = %err, "Could not clean up old binary");
            }
        }
    }
}

fn old_binary_path(exe: &Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

/// Parses a semver string like `"v0.2.0"`, `"0.2.1"`, or `"v1.2.3-rc.1"` into `(major, minor, patch)`.
pub fn parse_semver(s: &str) -> Option<(u64, u64, u64)> {
    let trimmed = s.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);

    // Drop optional pre-release (`-...`) or build metadata (`+...`) suffix.
    let core = stripped
        .split(['-', '+'])
        .next()
        .unwrap_or("")
        .trim();

    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Returns `true` if `latest` represents a strictly newer semantic version than `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

fn select_platform_asset<'a>(assets: &'a [GitHubAsset], target_os: &str) -> Option<&'a GitHubAsset> {
    let preferred: &[&str] = match target_os {
        "linux" => &["resona-linux-x86_64", "yt-music-fast-linux-x86_64"],
        "windows" => &["resona-windows-x86_64.exe", "yt-music-fast-windows-x86_64.exe"],
        _ => return None,
    };

    for candidate in preferred {
        if let Some(asset) = assets.iter().find(|a| a.name == *candidate) {
            return Some(asset);
        }
    }
    for candidate in preferred {
        if let Some(asset) = assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(candidate))
        {
            return Some(asset);
        }
    }
    None
}

fn find_checksums_asset(assets: &[GitHubAsset]) -> Option<&GitHubAsset> {
    assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt")
        .or_else(|| {
            assets
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        })
}

fn build_http_client(timeout: Option<Duration>) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .user_agent(format!("Resona/{CURRENT_VERSION}"))
        .connect_timeout(Duration::from_secs(15));
    if let Some(t) = timeout {
        builder = builder.timeout(t);
    }
    builder
        .build()
        .map_err(|e| format!("Failed to initialize HTTP client: {e}"))
}

/// Checks GitHub Releases for a newer version of Resona for the current platform.
pub async fn check_latest_release() -> Result<UpdateCheckResult, String> {
    let client = build_http_client(Some(Duration::from_secs(20)))?;
    let api_url = format!(
        "https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/latest"
    );
    let resp = client
        .get(&api_url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Could not reach GitHub Releases: {e}"))?;

    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err("No published releases found on GitHub yet.".to_owned());
    }
    if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::TOO_MANY_REQUESTS
    {
        return Err("GitHub API rate limit reached; try again later.".to_owned());
    }
    if !status.is_success() {
        return Err(format!("GitHub Releases returned HTTP {status}."));
    }

    let release: GitHubRelease = resp
        .json()
        .await
        .map_err(|e| format!("Failed to parse GitHub release metadata: {e}"))?;

    if !is_newer_version(CURRENT_VERSION, &release.tag_name) {
        return Ok(UpdateCheckResult::UpToDate {
            current: CURRENT_VERSION.to_owned(),
        });
    }

    let asset = select_platform_asset(&release.assets, std::env::consts::OS).ok_or_else(|| {
        format!(
            "Release {} does not contain a binary for this platform ({}).",
            release.tag_name,
            std::env::consts::OS
        )
    })?;

    let checksums_url = find_checksums_asset(&release.assets).map(|a| a.browser_download_url.clone());
    let version = release
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_owned();

    Ok(UpdateCheckResult::UpdateAvailable(ReleaseInfo {
        tag: release.tag_name,
        version,
        html_url: release.html_url,
        notes: release.body.unwrap_or_default(),
        asset_name: asset.name.clone(),
        asset_url: asset.browser_download_url.clone(),
        asset_size: asset.size,
        checksums_url,
    }))
}

fn is_dir_writable(dir: &Path) -> bool {
    let pid = std::process::id();
    let probe = dir.join(format!(".resona-write-probe-{pid}"));
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => {
            // Fallback probe name in case a stale file with the exact PID name existed.
            let probe2 = dir.join(format!(".resona-write-probe-{pid}-alt"));
            match OpenOptions::new().write(true).create_new(true).open(&probe2) {
                Ok(file) => {
                    drop(file);
                    let _ = fs::remove_file(&probe2);
                    true
                }
                Err(_) => false,
            }
        }
    }
}

fn emit_progress(tx: &Option<UnboundedSender<UpdateProgress>>, progress: UpdateProgress) {
    if let Some(sender) = tx {
        let _ = sender.send(progress);
    }
}

/// Downloads, SHA-256 verifies, atomically replaces the current binary, and relaunches Resona.
///
/// If `before_relaunch` is provided, it is invoked right after the updated binary is in place
/// and immediately BEFORE spawning the new process (used to release the single-instance lock
/// so the relaunched binary becomes primary without contention).
pub async fn download_and_install_update(
    release: &ReleaseInfo,
    progress_tx: Option<UnboundedSender<UpdateProgress>>,
    before_relaunch: Option<Box<dyn FnOnce() + Send>>,
) -> Result<InstallUpdateOutcome, String> {
    let current_exe =
        std::env::current_exe().map_err(|e| format!("Could not locate current executable: {e}"))?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| "Current executable has no parent directory.".to_owned())?;

    if !is_dir_writable(exe_dir) {
        return Ok(InstallUpdateOutcome::ExternalInstallRequired {
            release_url: release.html_url.clone(),
            reason: "Installed in a system directory; update via package manager or download from GitHub."
                .to_owned(),
        });
    }

    let tmp_path = exe_dir.join(".resona-update.tmp");
    let _ = fs::remove_file(&tmp_path);

    let result = download_verify_and_swap(
        release,
        &current_exe,
        &tmp_path,
        &progress_tx,
        before_relaunch,
    )
    .await;
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

async fn download_verify_and_swap(
    release: &ReleaseInfo,
    current_exe: &Path,
    tmp_path: &Path,
    progress_tx: &Option<UnboundedSender<UpdateProgress>>,
    before_relaunch: Option<Box<dyn FnOnce() + Send>>,
) -> Result<InstallUpdateOutcome, String> {
    let client = build_http_client(Some(Duration::from_secs(300)))?;

    let mut resp = client
        .get(&release.asset_url)
        .send()
        .await
        .map_err(|e| format!("Failed to start update download: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!(
            "Update download failed with HTTP {}.",
            resp.status()
        ));
    }

    let total = resp
        .content_length()
        .or_else(|| (release.asset_size > 0).then_some(release.asset_size));

    emit_progress(
        progress_tx,
        UpdateProgress::Downloading {
            downloaded: 0,
            total,
        },
    );

    let file = File::create(tmp_path)
        .map_err(|e| format!("Failed to create temporary update file: {e}"))?;
    let mut writer = BufWriter::new(file);
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_reported: u64 = 0;

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Download interrupted: {e}"))?
    {
        writer
            .write_all(&chunk)
            .map_err(|e| format!("Failed to write update data to disk: {e}"))?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;

        if downloaded.saturating_sub(last_reported) >= 65_536 {
            last_reported = downloaded;
            emit_progress(progress_tx, UpdateProgress::Downloading { downloaded, total });
        }
    }

    writer
        .flush()
        .map_err(|e| format!("Failed to flush downloaded update: {e}"))?;
    drop(writer);

    emit_progress(progress_tx, UpdateProgress::Downloading { downloaded, total });

    if downloaded == 0 {
        return Err("Downloaded update binary is empty.".to_owned());
    }

    let computed_sha256 = hasher.finalize_hex();

    emit_progress(progress_tx, UpdateProgress::Verifying);

    if let Some(checksums_url) = &release.checksums_url {
        let checksum_resp = client
            .get(checksums_url)
            .send()
            .await
            .map_err(|e| format!("Failed to download SHA256SUMS.txt: {e}"))?;
        if !checksum_resp.status().is_success() {
            return Err(format!(
                "Failed to fetch SHA256SUMS.txt (HTTP {}).",
                checksum_resp.status()
            ));
        }
        let checksum_text = checksum_resp
            .text()
            .await
            .map_err(|e| format!("Failed to read SHA256SUMS.txt: {e}"))?;

        let expected_sha256 = parse_sha256sums(&checksum_text, &release.asset_name).ok_or_else(
            || {
                format!(
                    "SHA256SUMS.txt does not contain a checksum entry for '{}'.",
                    release.asset_name
                )
            },
        )?;

        if !expected_sha256.eq_ignore_ascii_case(&computed_sha256) {
            return Err(format!(
                "SHA-256 verification failed for {} (expected {}, got {}).",
                release.asset_name, expected_sha256, computed_sha256
            ));
        }
    }

    emit_progress(progress_tx, UpdateProgress::Installing);
    replace_binary_and_relaunch(tmp_path, current_exe, progress_tx, before_relaunch)?;

    Ok(InstallUpdateOutcome::Relaunched)
}

#[cfg(unix)]
fn replace_binary_and_relaunch(
    tmp_path: &Path,
    current_exe: &Path,
    progress_tx: &Option<UnboundedSender<UpdateProgress>>,
    before_relaunch: Option<Box<dyn FnOnce() + Send>>,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(tmp_path, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("Failed to mark updated binary executable: {e}"))?;

    fs::rename(tmp_path, current_exe)
        .map_err(|e| format!("Failed to replace executable {}: {e}", current_exe.display()))?;

    emit_progress(progress_tx, UpdateProgress::ReadyToRestart);

    if let Some(release_lock) = before_relaunch {
        release_lock();
    }

    Command::new(current_exe)
        .spawn()
        .map_err(|e| format!("Updated binary installed, but failed to relaunch: {e}"))?;

    Ok(())
}

#[cfg(target_os = "windows")]
fn replace_binary_and_relaunch(
    tmp_path: &Path,
    current_exe: &Path,
    progress_tx: &Option<UnboundedSender<UpdateProgress>>,
    before_relaunch: Option<Box<dyn FnOnce() + Send>>,
) -> Result<(), String> {
    let old_exe = old_binary_path(current_exe);
    if old_exe.exists() {
        let _ = fs::remove_file(&old_exe);
    }

    fs::rename(current_exe, &old_exe).map_err(|e| {
        format!(
            "Failed to stage current executable for replacement ({}): {e}",
            old_exe.display()
        )
    })?;

    if let Err(e) = fs::rename(tmp_path, current_exe) {
        let _ = fs::rename(&old_exe, current_exe);
        return Err(format!("Failed to install updated executable: {e}"));
    }

    emit_progress(progress_tx, UpdateProgress::ReadyToRestart);

    if let Some(release_lock) = before_relaunch {
        release_lock();
    }

    Command::new(current_exe)
        .spawn()
        .map_err(|e| format!("Updated binary installed, but failed to relaunch: {e}"))?;

    Ok(())
}

#[cfg(all(not(unix), not(target_os = "windows")))]
fn replace_binary_and_relaunch(
    tmp_path: &Path,
    current_exe: &Path,
    progress_tx: &Option<UnboundedSender<UpdateProgress>>,
    before_relaunch: Option<Box<dyn FnOnce() + Send>>,
) -> Result<(), String> {
    fs::rename(tmp_path, current_exe)
        .map_err(|e| format!("Failed to replace executable: {e}"))?;
    emit_progress(progress_tx, UpdateProgress::ReadyToRestart);
    if let Some(release_lock) = before_relaunch {
        release_lock();
    }
    Command::new(current_exe)
        .spawn()
        .map_err(|e| format!("Updated binary installed, but failed to relaunch: {e}"))?;
    Ok(())
}

/// Parses standard `SHA256SUMS.txt` content and returns the lowercase 64-char hex digest for `asset_name`.
pub fn parse_sha256sums(content: &str, asset_name: &str) -> Option<String> {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut split = line.splitn(2, |c: char| c.is_ascii_whitespace());
        let hash = split.next()?.trim();
        let rest = split.next()?.trim();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let filename = rest
            .strip_prefix('*')
            .unwrap_or(rest)
            .trim()
            .trim_start_matches("./")
            .trim_start_matches(".\\");

        let basename = filename
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(filename);

        if filename == asset_name
            || basename == asset_name
            || basename.eq_ignore_ascii_case(asset_name)
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Pure-Rust FIPS 180-4 SHA-256 (zero external crate dependencies)
// ---------------------------------------------------------------------------

const SHA256_INIT: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
    0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
    0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
    0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
    0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
    0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
    0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
    0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
    0xc671_78f2,
];

struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buf_len: usize,
    total_bytes: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: SHA256_INIT,
            buffer: [0u8; 64],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);

        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buffer[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];

            if self.buf_len == 64 {
                let block = self.buffer;
                Self::compress(&mut self.state, &block);
                self.buf_len = 0;
            }
        }

        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            Self::compress(&mut self.state, &block);
            data = &data[64..];
        }

        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.buffer[self.buf_len] = 0x80;
        self.buf_len += 1;

        if self.buf_len > 56 {
            self.buffer[self.buf_len..].fill(0);
            let block = self.buffer;
            Self::compress(&mut self.state, &block);
            self.buf_len = 0;
        }

        self.buffer[self.buf_len..56].fill(0);
        self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buffer;
        Self::compress(&mut self.state, &block);

        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn finalize_hex(self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let digest = self.finalize();
        let mut s = String::with_capacity(64);
        for byte in digest {
            s.push(HEX[(byte >> 4) as usize] as char);
            s.push(HEX[(byte & 0x0f) as usize] as char);
        }
        s
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;

        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha256_hex(input: &[u8]) -> String {
        let mut h = Sha256::new();
        h.update(input);
        h.finalize_hex()
    }

    #[test]
    fn semver_parsing_and_comparison() {
        assert_eq!(parse_semver("0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_semver("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_semver("V1.10.3"), Some((1, 10, 3)));
        assert_eq!(parse_semver("  v2.0.1-rc.1+build.5  "), Some((2, 0, 1)));
        assert_eq!(parse_semver("0.2"), None);
        assert_eq!(parse_semver("1.2.3.4"), None);
        assert_eq!(parse_semver("invalid"), None);
        assert_eq!(parse_semver(""), None);

        assert!(is_newer_version("0.2.0", "v0.2.1"));
        assert!(is_newer_version("0.2.0", "0.3.0"));
        assert!(is_newer_version("0.9.9", "v1.0.0"));
        assert!(!is_newer_version("0.2.0", "v0.2.0"));
        assert!(!is_newer_version("0.2.1", "v0.2.0"));
        assert!(!is_newer_version("0.2.0", "not-a-version"));
    }

    #[test]
    fn sha256_fips_180_4_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // 56-byte input (exercises two-block padding rollover)
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // 112-byte multi-block vector
        let multi = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
        assert_eq!(
            sha256_hex(multi),
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1"
        );

        // Streaming in irregular chunk sizes must match single-shot hash.
        let mut streaming = Sha256::new();
        for chunk in multi.chunks(7) {
            streaming.update(chunk);
        }
        assert_eq!(
            streaming.finalize_hex(),
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1"
        );
    }

    #[test]
    fn sha256sums_parsing() {
        let sample = "\
# Release checksums
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  resona-linux-x86_64
BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD *./resona-windows-x86_64.exe
not-a-hash  broken-file
";
        assert_eq!(
            parse_sha256sums(sample, "resona-linux-x86_64").as_deref(),
            Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
        assert_eq!(
            parse_sha256sums(sample, "resona-windows-x86_64.exe").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(parse_sha256sums(sample, "broken-file"), None);
        assert_eq!(parse_sha256sums(sample, "missing-asset"), None);
    }

    #[test]
    fn platform_asset_selection_prefers_resona_and_falls_back() {
        let make = |name: &str| GitHubAsset {
            name: name.to_owned(),
            browser_download_url: format!("https://example.com/{name}"),
            size: 1024,
        };

        let mixed = vec![
            make("yt-music-fast-linux-x86_64"),
            make("resona-linux-x86_64"),
            make("yt-music-fast-windows-x86_64.exe"),
            make("resona-windows-x86_64.exe"),
            make("SHA256SUMS.txt"),
        ];
        assert_eq!(
            select_platform_asset(&mixed, "linux").map(|a| a.name.as_str()),
            Some("resona-linux-x86_64")
        );
        assert_eq!(
            select_platform_asset(&mixed, "windows").map(|a| a.name.as_str()),
            Some("resona-windows-x86_64.exe")
        );
        assert_eq!(
            find_checksums_asset(&mixed).map(|a| a.name.as_str()),
            Some("SHA256SUMS.txt")
        );

        let legacy_only = vec![
            make("yt-music-fast-linux-x86_64"),
            make("yt-music-fast-windows-x86_64.exe"),
        ];
        assert_eq!(
            select_platform_asset(&legacy_only, "linux").map(|a| a.name.as_str()),
            Some("yt-music-fast-linux-x86_64")
        );
        assert_eq!(
            select_platform_asset(&legacy_only, "windows").map(|a| a.name.as_str()),
            Some("yt-music-fast-windows-x86_64.exe")
        );
        assert!(select_platform_asset(&legacy_only, "macos").is_none());
    }
}

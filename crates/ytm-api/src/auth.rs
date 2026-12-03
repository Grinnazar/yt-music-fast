use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use directories::ProjectDirs;
use sha1::{Digest, Sha1};
use ytm_core::{SessionData, YtmError};

pub const YTM_ORIGIN: &str = "https://music.youtube.com";
pub const YT_ORIGIN: &str = "https://www.youtube.com";

/// Returns the application configuration directory (`ProjectDirs::from("io", "resona", "resona")`).
pub fn config_dir() -> Result<PathBuf, YtmError> {
    ProjectDirs::from("io", "resona", "resona")
        .map(|dirs| dirs.config_dir().to_path_buf())
        .ok_or_else(|| YtmError::Io("unable to resolve application config directory".into()))
}

/// Returns the legacy pre-rebrand configuration directory (`yt-music-fast`) for seamless session migration.
pub fn legacy_config_dir() -> Option<PathBuf> {
    ProjectDirs::from("io", "ytmusicfast", "yt-music-fast")
        .map(|dirs| dirs.config_dir().to_path_buf())
}

/// Returns the default `session.json` file path.
pub fn session_file_path() -> Result<PathBuf, YtmError> {
    Ok(config_dir()?.join("session.json"))
}

/// Returns the legacy `yt-music-fast/session.json` file path, if resolvable.
pub fn legacy_session_file_path() -> Option<PathBuf> {
    legacy_config_dir().map(|dir| dir.join("session.json"))
}

/// Loads persisted `SessionData` from the default `session.json` path, falling back to
/// the legacy `yt-music-fast/session.json` path and migrating it forward if found.
pub fn load_session_from_disk() -> Result<Option<SessionData>, YtmError> {
    let primary = session_file_path()?;
    let legacy = legacy_session_file_path();
    load_session_with_fallback(&primary, legacy.as_deref())
}

/// Loads `SessionData` from `primary`, or falls back to `legacy` (and migrates it into `primary`).
pub fn load_session_with_fallback(
    primary: &Path,
    legacy: Option<&Path>,
) -> Result<Option<SessionData>, YtmError> {
    if let Some(session) = load_session_from_path(primary)? {
        return Ok(Some(session));
    }
    if let Some(legacy_path) = legacy {
        if legacy_path != primary {
            if let Some(session) = load_session_from_path(legacy_path)? {
                if let Err(err) = save_session_to_path(primary, &session) {
                    tracing::warn!(
                        error = %err,
                        "loaded legacy yt-music-fast session but failed to migrate to resona config dir"
                    );
                } else {
                    tracing::info!(
                        from = %legacy_path.display(),
                        to = %primary.display(),
                        "migrated saved YouTube Music session to Resona config directory"
                    );
                }
                return Ok(Some(session));
            }
        }
    }
    Ok(None)
}

/// Loads persisted `SessionData` from an explicit path, returning `Ok(None)` if missing.
pub fn load_session_from_path(path: &Path) -> Result<Option<SessionData>, YtmError> {
    match fs::read_to_string(path) {
        Ok(content) => {
            let session: SessionData = serde_json::from_str(&content)
                .map_err(|e| YtmError::Parse(format!("corrupt session.json: {e}")))?;
            Ok(Some(session))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(YtmError::Io(format!("failed to read session file: {err}"))),
    }
}

/// Persists `SessionData` to the default `session.json` path with restrictive Unix permissions.
pub fn save_session_to_disk(session: &SessionData) -> Result<(), YtmError> {
    let path = session_file_path()?;
    save_session_to_path(&path, session)
}

/// Persists `SessionData` to an explicit path (`0o700` dir, `0o600` file on Unix).
pub fn save_session_to_path(path: &Path, session: &SessionData) -> Result<(), YtmError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
    }

    let serialized = serde_json::to_string_pretty(session)
        .map_err(|e| YtmError::Parse(format!("failed to serialize session: {e}")))?;

    let tmp_path = path.with_extension("json.tmp");
    write_restricted_file(&tmp_path, serialized.as_bytes())?;
    fs::rename(&tmp_path, path)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }

    Ok(())
}

fn write_restricted_file(path: &Path, bytes: &[u8]) -> Result<(), YtmError> {
    use std::io::Write;

    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }

    Ok(())
}

/// Deletes the default `session.json` file (and any legacy `yt-music-fast` copy) if present.
pub fn delete_session_on_disk() -> Result<(), YtmError> {
    let path = session_file_path()?;
    delete_session_at_path(&path)?;
    if let Some(legacy) = legacy_session_file_path() {
        if legacy != path {
            let _ = delete_session_at_path(&legacy);
        }
    }
    Ok(())
}

/// Deletes a session file at `path`, ignoring `NotFound`.
pub fn delete_session_at_path(path: &Path) -> Result<(), YtmError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(YtmError::Io(format!("failed to remove session file: {err}"))),
    }
}

/// Extracts a cookie value by exact name from a `Cookie` header string.
pub fn extract_cookie_value<'a>(cookie_header: &'a str, name: &str) -> Option<&'a str> {
    for part in cookie_header.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == name {
                let val = v.trim();
                if !val.is_empty() {
                    return Some(val);
                }
            }
        }
    }
    None
}

fn sha1_sapisid_hash(ts: u64, value: &str, origin: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(format!("{ts} {value} {origin}").as_bytes());
    hex::encode(hasher.finalize())
}

/// Computes the `Authorization` header value (`SAPISIDHASH` + optional `SAPISID1PHASH`/`SAPISID3PHASH`)
/// for a specific Unix timestamp and origin.
pub fn compute_authorization_header_at(
    cookie_header: &str,
    origin: &str,
    timestamp_secs: u64,
) -> Result<String, YtmError> {
    let s3p = extract_cookie_value(cookie_header, "__Secure-3PAPISID");
    let s1p = extract_cookie_value(cookie_header, "__Secure-1PAPISID");
    let sapisid_raw = extract_cookie_value(cookie_header, "SAPISID");

    let primary = s3p.or(sapisid_raw).ok_or_else(|| {
        YtmError::InvalidAuth(
            "Cookie is missing SAPISID and __Secure-3PAPISID; ensure you are signed in to music.youtube.com".into(),
        )
    })?;

    let mut parts = vec![format!(
        "SAPISIDHASH {timestamp_secs}_{}",
        sha1_sapisid_hash(timestamp_secs, primary, origin)
    )];

    if let Some(val_1p) = s1p {
        parts.push(format!(
            "SAPISID1PHASH {timestamp_secs}_{}",
            sha1_sapisid_hash(timestamp_secs, val_1p, origin)
        ));
    }

    if let Some(val_3p) = s3p {
        parts.push(format!(
            "SAPISID3PHASH {timestamp_secs}_{}",
            sha1_sapisid_hash(timestamp_secs, val_3p, origin)
        ));
    }

    Ok(parts.join(" "))
}

/// Computes the `Authorization` header value for a specific origin using the current time.
pub fn compute_authorization_header_for_origin(
    cookie_header: &str,
    origin: &str,
) -> Result<String, YtmError> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| YtmError::Api(format!("system clock error: {e}")))?
        .as_secs();
    compute_authorization_header_at(cookie_header, origin, ts)
}

/// Computes the `Authorization` header value for `https://music.youtube.com` using the current time.
pub fn compute_authorization_header(cookie_header: &str) -> Result<String, YtmError> {
    compute_authorization_header_for_origin(cookie_header, YTM_ORIGIN)
}

#[derive(Default)]
struct ExtractedHeaders {
    cookie: Option<String>,
    auth_user: Option<String>,
    page_id: Option<String>,
}

impl ExtractedHeaders {
    fn record_header(&mut self, name: &str, value: &str) {
        let key = name.trim().to_ascii_lowercase();
        let val = value.trim();
        if val.is_empty() {
            return;
        }
        match key.as_str() {
            "cookie" => self.cookie = Some(val.to_string()),
            "x-goog-authuser" => self.auth_user = Some(val.to_string()),
            "x-goog-pageid" => self.page_id = Some(val.to_string()),
            _ => {}
        }
    }

    fn record_header_line(&mut self, line: &str) {
        if let Some((name, value)) = line.split_once(':') {
            self.record_header(name, value);
        }
    }
}

/// Parses user-pasted authentication input from:
/// - Browser DevTools "Copy as cURL (bash)"
/// - Browser DevTools "Copy as cURL (cmd)"
/// - Browser DevTools "Copy as fetch"
/// - Raw HTTP request headers
/// - Raw `Cookie` string
pub fn parse_auth_input(raw_input: &str) -> Result<SessionData, YtmError> {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return Err(YtmError::InvalidAuth(
            "authentication input is empty".into(),
        ));
    }

    let extracted = if looks_like_curl(trimmed) {
        parse_curl_input(trimmed)
    } else if looks_like_fetch(trimmed) {
        parse_fetch_input(trimmed)
    } else if looks_like_raw_headers(trimmed) {
        parse_raw_headers_input(trimmed)
    } else {
        parse_raw_cookie_input(trimmed)
    };

    finalize_session(extracted)
}

fn finalize_session(extracted: ExtractedHeaders) -> Result<SessionData, YtmError> {
    let raw_cookie = extracted.cookie.ok_or_else(|| {
        YtmError::InvalidAuth(
            "no Cookie header found; paste 'Copy as cURL', 'Copy as fetch', raw headers, or a Cookie string from music.youtube.com".into(),
        )
    })?;

    let cookie = sanitize_cookie(&raw_cookie)?;
    if extract_cookie_value(&cookie, "__Secure-3PAPISID").is_none()
        && extract_cookie_value(&cookie, "SAPISID").is_none()
    {
        return Err(YtmError::InvalidAuth(
            "Cookie does not contain SAPISID or __Secure-3PAPISID; make sure you are signed into music.youtube.com and copied a youtubei request".into(),
        ));
    }

    let auth_user = extracted
        .auth_user
        .map(|s| sanitize_header_value(&s, "X-Goog-AuthUser"))
        .transpose()?
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "0".to_string());

    let page_id = extracted
        .page_id
        .map(|s| sanitize_header_value(&s, "X-Goog-PageId"))
        .transpose()?
        .filter(|s| !s.is_empty());

    Ok(SessionData {
        cookie,
        auth_user,
        page_id,
        account: None,
    })
}

fn sanitize_cookie(raw: &str) -> Result<String, YtmError> {
    let mut s = raw.trim();
    if let Some(rest) = strip_ascii_prefix_ignore_case(s, "cookie:") {
        s = rest.trim();
    }
    // Strip accidental outer quotes if the entire cookie string was pasted quoted.
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        s = s[1..s.len() - 1].trim();
    }
    sanitize_header_value(s, "Cookie")
}

fn sanitize_header_value(raw: &str, field_name: &str) -> Result<String, YtmError> {
    let cleaned = raw.trim();
    if cleaned.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
        return Err(YtmError::InvalidAuth(format!(
            "{field_name} contains invalid control characters"
        )));
    }
    Ok(cleaned.to_string())
}

fn strip_ascii_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn looks_like_curl(s: &str) -> bool {
    let first_word = s.split_whitespace().next().unwrap_or("");
    first_word.eq_ignore_ascii_case("curl")
        || first_word.eq_ignore_ascii_case("curl.exe")
        || first_word.eq_ignore_ascii_case("$curl")
}

fn looks_like_fetch(s: &str) -> bool {
    let trimmed = s.trim_start();
    trimmed.starts_with("fetch(")
        || trimmed.starts_with("await fetch(")
        || trimmed.starts_with("window.fetch(")
        || (trimmed.contains("fetch(") && trimmed.contains("headers"))
}

fn looks_like_raw_headers(s: &str) -> bool {
    // Raw HTTP headers have multiple lines with `Header-Name: value`, or start with an HTTP verb / `Cookie:`.
    if strip_ascii_prefix_ignore_case(s, "cookie:").is_some() && !s.contains('\n') {
        return true;
    }
    let mut header_like_lines = 0usize;
    for line in s.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        if l.starts_with("POST ") || l.starts_with("GET ") || l.starts_with("OPTIONS ") {
            return true;
        }
        if let Some((name, _)) = l.split_once(':') {
            let n = name.trim();
            if !n.is_empty()
                && !n.contains('=')
                && n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b':')
            {
                header_like_lines += 1;
            }
        }
    }
    header_like_lines >= 2
}

fn is_cmd_curl(s: &str) -> bool {
    s.contains("^\"")
        || s.contains("^\n")
        || s.contains("^\r\n")
        || s.lines().any(|l| l.trim_end().ends_with('^'))
}

fn parse_curl_input(s: &str) -> ExtractedHeaders {
    let tokens = if is_cmd_curl(s) {
        tokenize_curl_cmd(s)
    } else {
        tokenize_curl_bash(s)
    };

    let mut out = ExtractedHeaders::default();
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok == "-H" || tok == "--header" {
            if let Some(val) = tokens.get(i + 1) {
                out.record_header_line(val);
                i += 2;
                continue;
            }
        } else if let Some(val) = tok.strip_prefix("--header=") {
            out.record_header_line(val);
        } else if let Some(val) = tok.strip_prefix("-H") {
            if !val.is_empty() {
                out.record_header_line(val);
            }
        } else if tok == "-b" || tok == "--cookie" {
            if let Some(val) = tokens.get(i + 1) {
                if !val.trim().is_empty() {
                    out.cookie = Some(val.trim().to_string());
                }
                i += 2;
                continue;
            }
        } else if let Some(val) = tok.strip_prefix("--cookie=") {
            if !val.trim().is_empty() {
                out.cookie = Some(val.trim().to_string());
            }
        } else if let Some(val) = tok.strip_prefix("-b") {
            if !val.is_empty() {
                out.cookie = Some(val.trim().to_string());
            }
        }
        i += 1;
    }

    out
}

/// Tokenizes POSIX / Bash cURL commands supporting line continuations (`\\\n`),
/// single quotes (`'...'` including `'\''`), ANSI-C quotes (`$'...'`), and double quotes (`"..."`).
fn tokenize_curl_bash(input: &str) -> Vec<String> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        // Line continuation outside quotes: `\<CR><LF>` or `\<LF>`
        if c == '\\' {
            if i + 1 < chars.len() && chars[i + 1] == '\n' {
                i += 2;
                continue;
            }
            if i + 2 < chars.len() && chars[i + 1] == '\r' && chars[i + 2] == '\n' {
                i += 3;
                continue;
            }
            if i + 1 < chars.len() {
                in_token = true;
                current.push(chars[i + 1]);
                i += 2;
                continue;
            }
        }

        if c.is_whitespace() {
            if in_token {
                tokens.push(std::mem::take(&mut current));
                in_token = false;
            }
            i += 1;
            continue;
        }

        // ANSI-C quoting: $'...'
        if c == '$' && i + 1 < chars.len() && chars[i + 1] == '\'' {
            in_token = true;
            i += 2;
            while i < chars.len() && chars[i] != '\'' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    match next {
                        'n' => current.push('\n'),
                        'r' => current.push('\r'),
                        't' => current.push('\t'),
                        '\\' => current.push('\\'),
                        '\'' => current.push('\''),
                        '"' => current.push('"'),
                        other => current.push(other),
                    }
                    i += 2;
                } else {
                    current.push(chars[i]);
                    i += 1;
                }
            }
            if i < chars.len() && chars[i] == '\'' {
                i += 1;
            }
            continue;
        }

        // Single-quoted segment: '...'
        if c == '\'' {
            in_token = true;
            i += 1;
            while i < chars.len() && chars[i] != '\'' {
                current.push(chars[i]);
                i += 1;
            }
            if i < chars.len() && chars[i] == '\'' {
                i += 1;
            }
            continue;
        }

        // Double-quoted segment: "..."
        if c == '"' {
            in_token = true;
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    if matches!(next, '"' | '\\' | '$' | '`' | '\n') {
                        if next != '\n' {
                            current.push(next);
                        }
                        i += 2;
                        continue;
                    }
                }
                current.push(chars[i]);
                i += 1;
            }
            if i < chars.len() && chars[i] == '"' {
                i += 1;
            }
            continue;
        }

        in_token = true;
        current.push(c);
        i += 1;
    }

    if in_token {
        tokens.push(current);
    }

    tokens
}

/// Tokenizes Windows CMD cURL commands (Chrome DevTools `^"...^"` + `^\n` continuations,
/// and Firefox CMD `"..."` + `^\n` continuations).
fn tokenize_curl_cmd(input: &str) -> Vec<String> {
    // First strip cmd line continuations: `^` followed by optional spaces/CR and `\n`.
    let mut joined = String::with_capacity(input.len());
    let mut lines = input.lines().peekable();
    while let Some(line) = lines.next() {
        let trimmed_end = line.trim_end_matches([' ', '\t', '\r']);
        if let Some(without_caret) = trimmed_end.strip_suffix('^') {
            joined.push_str(without_caret);
            joined.push(' ');
        } else {
            joined.push_str(line);
            if lines.peek().is_some() {
                joined.push(' ');
            }
        }
    }

    let chars: Vec<char> = joined.chars().collect();
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            if in_token {
                tokens.push(std::mem::take(&mut current));
                in_token = false;
            }
            i += 1;
            continue;
        }

        // Chrome CMD quoted argument: `^" ... ^"`
        if c == '^' && i + 1 < chars.len() && chars[i + 1] == '"' {
            in_token = true;
            i += 2;
            while i < chars.len() {
                // Escaped quote inside Chrome CMD string: `\^"` or `^\^"`
                if chars[i] == '\\' && i + 2 < chars.len() && chars[i + 1] == '^' && chars[i + 2] == '"'
                {
                    current.push('"');
                    i += 3;
                    continue;
                }
                if chars[i] == '^'
                    && i + 3 < chars.len()
                    && chars[i + 1] == '\\'
                    && chars[i + 2] == '^'
                    && chars[i + 3] == '"'
                {
                    current.push('"');
                    i += 4;
                    continue;
                }
                // Closing `^"`
                if chars[i] == '^' && i + 1 < chars.len() && chars[i + 1] == '"' {
                    i += 2;
                    break;
                }
                // Caret escape inside `^"...^"`: `^^` -> `^`, `^%` -> `%`, `^&` -> `&`, etc.
                if chars[i] == '^' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    current.push(next);
                    i += 2;
                    continue;
                }
                // Chrome CMD escapes `%` as `%%` (or `^%` handled above)
                if chars[i] == '%' && i + 1 < chars.len() && chars[i + 1] == '%' {
                    current.push('%');
                    i += 2;
                    continue;
                }
                current.push(chars[i]);
                i += 1;
            }
            continue;
        }

        // Standard double-quoted argument in CMD (Firefox / PowerShell)
        if c == '"' {
            in_token = true;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() && chars[i + 1] == '"' {
                    current.push('"');
                    i += 2;
                    continue;
                }
                if chars[i] == '"' && i + 1 < chars.len() && chars[i + 1] == '"' {
                    current.push('"');
                    i += 2;
                    continue;
                }
                if chars[i] == '"' {
                    i += 1;
                    break;
                }
                if chars[i] == '^' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    if matches!(next, '^' | '&' | '|' | '<' | '>' | '%' | '!') {
                        current.push(next);
                        i += 2;
                        continue;
                    }
                }
                current.push(chars[i]);
                i += 1;
            }
            continue;
        }

        // Caret escape outside quotes
        if c == '^' && i + 1 < chars.len() {
            in_token = true;
            current.push(chars[i + 1]);
            i += 2;
            continue;
        }

        in_token = true;
        current.push(c);
        i += 1;
    }

    if in_token {
        tokens.push(current);
    }

    tokens
}

/// Parses Browser DevTools "Copy as fetch" JavaScript snippets.
fn parse_fetch_input(s: &str) -> ExtractedHeaders {
    let mut out = ExtractedHeaders::default();

    // Try extracting the `"headers": { ... }` block first, falling back to scanning the whole input.
    let scope = extract_headers_object_slice(s).unwrap_or(s);

    // If the scope is valid JSON, parse it directly.
    if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(scope) {
        for (k, v) in map {
            if let Some(val) = v.as_str() {
                out.record_header(&k, val);
            }
        }
        if out.cookie.is_some() {
            return out;
        }
    }

    // Fallback JS object key-value parser (supports single quotes, unquoted keys, trailing commas).
    for (k, v) in scan_js_string_kv_pairs(scope) {
        out.record_header(&k, &v);
    }

    out
}

fn extract_headers_object_slice(s: &str) -> Option<&str> {
    let lower = s.to_ascii_lowercase();
    let idx = lower.find("\"headers\"")
        .or_else(|| lower.find("'headers'"))
        .or_else(|| lower.find("headers:"))?;
    let rest = &s[idx..];
    let brace_rel = rest.find('{')?;
    let start = idx + brace_rel;

    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut escaped = false;

    for (offset, &b) in bytes[start..].iter().enumerate() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(&s[start..=start + offset]);
                }
            }
            _ => {}
        }
    }
    None
}

fn scan_js_string_kv_pairs(s: &str) -> Vec<(String, String)> {
    let chars: Vec<char> = s.chars().collect();
    let mut pairs = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        // Parse key (quoted or bare identifier)
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == '{' || chars[i] == ',') {
            i += 1;
        }
        if i >= chars.len() || chars[i] == '}' {
            break;
        }

        let key = if chars[i] == '"' || chars[i] == '\'' {
            let (k, next_i) = read_js_quoted_string(&chars, i);
            i = next_i;
            k
        } else {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '-' || chars[i] == '_')
            {
                i += 1;
            }
            if i == start {
                i += 1;
                continue;
            }
            chars[start..i].iter().collect()
        };

        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() || chars[i] != ':' {
            continue;
        }
        i += 1; // skip ':'

        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
            let (val, next_i) = read_js_quoted_string(&chars, i);
            i = next_i;
            pairs.push((key, val));
        }
    }

    pairs
}

fn read_js_quoted_string(chars: &[char], start: usize) -> (String, usize) {
    let quote = chars[start];
    let mut out = String::new();
    let mut i = start + 1;

    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            let next = chars[i + 1];
            match next {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                '\'' => out.push('\''),
                other => out.push(other),
            }
            i += 2;
            continue;
        }
        if c == quote {
            i += 1;
            break;
        }
        out.push(c);
        i += 1;
    }

    (out, i)
}

fn parse_raw_headers_input(s: &str) -> ExtractedHeaders {
    let mut out = ExtractedHeaders::default();
    for line in s.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with("POST ") || l.starts_with("GET ") || l.starts_with(':') {
            continue;
        }
        out.record_header_line(l);
    }
    out
}

fn parse_raw_cookie_input(s: &str) -> ExtractedHeaders {
    // Join accidental line wraps in raw cookie pastes only if no header colons.
    let single_line: String = s
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");

    let mut out = ExtractedHeaders::default();
    if let Some(rest) = strip_ascii_prefix_ignore_case(&single_line, "cookie:") {
        out.cookie = Some(rest.trim().to_string());
    } else {
        out.cookie = Some(single_line);
    }
    out
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    #[test]
    fn loads_and_migrates_legacy_session_into_resona_dir() {
        let base = std::env::temp_dir().join(format!(
            "resona-auth-migrate-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let legacy_path = base.join("yt-music-fast").join("session.json");
        let primary_path = base.join("resona").join("session.json");

        let legacy_session = SessionData {
            cookie: "SAPISID=test123; __Secure-3PAPISID=test456".into(),
            auth_user: "0".into(),
            page_id: None,
            account: None,
        };
        save_session_to_path(&legacy_path, &legacy_session).expect("save legacy session");
        assert!(!primary_path.exists());

        let loaded = load_session_with_fallback(&primary_path, Some(&legacy_path))
            .expect("load with fallback")
            .expect("session should be found from legacy path");
        assert_eq!(loaded.cookie, legacy_session.cookie);
        assert!(primary_path.exists(), "session should be migrated to new path");

        let _ = fs::remove_dir_all(&base);
    }
}

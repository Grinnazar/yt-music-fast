use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, RANGE, USER_AGENT};
use reqwest::StatusCode;
use symphonia::core::io::MediaSource;
use tokio::runtime::Handle;
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tracing::{debug, warn};
use ytm_core::{AudioStreamInfo, StreamResolver};

/// Fixed download chunk size (256 KiB).
pub const CHUNK_SIZE: usize = 256 * 1024;
/// Strictly bounded LRU slot count (32 * 256 KiB = 8 MiB maximum cache RAM).
pub const MAX_CACHED_CHUNKS: usize = 32;
/// Maximum cached bytes across all LRU slots (8 MiB).
pub const MAX_CACHE_BYTES: usize = CHUNK_SIZE * MAX_CACHED_CHUNKS;
/// Pinned header prefix covering MP4 `init_range` / `index_range` (`ftyp`/`moov`/`sidx`).
pub const HEADER_PIN_SIZE: usize = 64 * 1024;
/// Number of chunks the background prefetcher stays ahead of the read cursor.
pub const PREFETCH_AHEAD: u64 = 3;

const MAX_REFRESH_ATTEMPTS: usize = 2;
const MAX_TRANSIENT_RETRIES: usize = 2;

struct CachedChunk {
    data: Arc<Vec<u8>>,
    last_used: u64,
}

struct CacheState {
    url: String,
    user_agent: String,
    total_len: Option<u64>,
    header_pin: Option<Arc<Vec<u8>>>,
    /// Progressively streamed prefix of chunk 0 while chunk 0's HTTP body is still downloading,
    /// allowing Symphonia probe & initial AAC frame decode to start on the very first packets.
    partial_chunk0: Vec<u8>,
    chunks: HashMap<u64, CachedChunk>,
    cached_bytes: usize,
    in_flight: HashSet<u64>,
    chunk_errors: HashMap<u64, String>,
    access_clock: u64,
}

impl CacheState {
    fn next_tick(&mut self) -> u64 {
        self.access_clock = self.access_clock.wrapping_add(1);
        self.access_clock
    }

    fn get_chunk(&mut self, chunk_idx: u64) -> Option<Arc<Vec<u8>>> {
        let tick = self.next_tick();
        if let Some(entry) = self.chunks.get_mut(&chunk_idx) {
            entry.last_used = tick;
            return Some(Arc::clone(&entry.data));
        }
        None
    }

    fn insert_chunk(&mut self, chunk_idx: u64, data: Vec<u8>) -> usize {
        if chunk_idx == 0 {
            self.partial_chunk0.clear();
            self.partial_chunk0.shrink_to_fit();
            if self.header_pin.is_none() && !data.is_empty() {
                let pin_len = data.len().min(HEADER_PIN_SIZE);
                self.header_pin = Some(Arc::new(data[..pin_len].to_vec()));
            }
        }

        let tick = self.next_tick();
        if let Some(prev) = self.chunks.remove(&chunk_idx) {
            self.cached_bytes = self.cached_bytes.saturating_sub(prev.data.len());
        } else if self.chunks.len() >= MAX_CACHED_CHUNKS {
            if let Some(evict_idx) = self
                .chunks
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(&idx, _)| idx)
            {
                if let Some(evicted) = self.chunks.remove(&evict_idx) {
                    self.cached_bytes = self.cached_bytes.saturating_sub(evicted.data.len());
                }
            }
        }

        let len = data.len();
        self.chunks.insert(
            chunk_idx,
            CachedChunk {
                data: Arc::new(data),
                last_used: tick,
            },
        );
        self.cached_bytes = self.cached_bytes.saturating_add(len);
        self.chunk_errors.remove(&chunk_idx);
        self.cached_bytes
    }
}

struct StreamShared {
    rt_handle: Handle,
    http: reqwest::Client,
    resolver: Arc<dyn StreamResolver>,
    video_id: String,
    state: Mutex<CacheState>,
    condvar: Condvar,
    refresh_lock: AsyncMutex<()>,
    read_chunk_idx: AtomicU64,
    buffered_bytes: Arc<AtomicUsize>,
    cancelled: Arc<AtomicBool>,
    prefetch_notify: Notify,
    cancel_notify: Notify,
}

impl StreamShared {
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn cancel(&self) {
        if !self.cancelled.swap(true, Ordering::AcqRel) {
            self.cancel_notify.notify_waiters();
            self.prefetch_notify.notify_waiters();
            self.condvar.notify_all();
        }
    }

    fn total_chunks(&self, total_len: u64) -> u64 {
        total_len.div_ceil(CHUNK_SIZE as u64)
    }
}

/// Ensures `in_flight` is always cleared and waiters are notified even on cancel/panic.
struct InFlightGuard {
    shared: Arc<StreamShared>,
    chunk_idx: u64,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.in_flight.remove(&self.chunk_idx);
        drop(state);
        self.shared.condvar.notify_all();
    }
}

/// Bounded 8 MiB sliding-window HTTP Range `MediaSource` for Symphonia.
///
/// Features:
/// - Fixed 256 KiB chunks stored in a strictly bounded 32-slot LRU cache (max 8 MiB).
/// - Pinned 64 KiB header prefix so MP4 metadata seeks never re-download headers.
/// - Background tokio prefetcher staying 2-4 chunks ahead and pivoting on `Seek`.
/// - Automatic HTTP 403 / 410 stream URL refresh via `StreamResolver::resolve_stream(_, true)`.
pub struct ChunkedHttpSource {
    shared: Arc<StreamShared>,
    pos: u64,
}

impl ChunkedHttpSource {
    pub fn new(
        rt_handle: Handle,
        http: reqwest::Client,
        resolver: Arc<dyn StreamResolver>,
        video_id: String,
        stream_info: AudioStreamInfo,
        buffered_bytes: Arc<AtomicUsize>,
        cancelled: Arc<AtomicBool>,
    ) -> Self {
        buffered_bytes.store(0, Ordering::Relaxed);

        let shared = Arc::new(StreamShared {
            rt_handle: rt_handle.clone(),
            http,
            resolver,
            video_id,
            state: Mutex::new(CacheState {
                url: stream_info.url,
                user_agent: stream_info.user_agent,
                total_len: stream_info.content_length,
                header_pin: None,
                partial_chunk0: Vec::new(),
                chunks: HashMap::with_capacity(MAX_CACHED_CHUNKS),
                cached_bytes: 0,
                in_flight: HashSet::new(),
                chunk_errors: HashMap::new(),
                access_clock: 0,
            }),
            condvar: Condvar::new(),
            refresh_lock: AsyncMutex::new(()),
            read_chunk_idx: AtomicU64::new(0),
            buffered_bytes,
            cancelled,
            prefetch_notify: Notify::new(),
            cancel_notify: Notify::new(),
        });

        // Spawn background prefetcher staying PREFETCH_AHEAD chunks ahead of cursor.
        let prefetch_shared = Arc::clone(&shared);
        rt_handle.spawn(async move {
            run_prefetcher(prefetch_shared).await;
        });

        Self { shared, pos: 0 }
    }

    /// Returns the shared atomic tracking current cached bytes in RAM (<= 8 MiB).
    pub fn buffered_bytes(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.shared.buffered_bytes)
    }

    /// Returns the shared cancellation flag.
    pub fn cancelled_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.shared.cancelled)
    }

    /// Immediately cancels all active/future HTTP requests and unblocks any `Read` waiter.
    pub fn cancel(&self) {
        self.shared.cancel();
    }

    #[cfg(test)]
    pub fn cached_chunk_count(&self) -> usize {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .chunks
            .len()
    }

    #[cfg(test)]
    pub fn has_pinned_header(&self) -> bool {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .header_pin
            .is_some()
    }

    #[cfg(test)]
    pub fn current_url(&self) -> String {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .url
            .clone()
    }

    fn update_read_cursor(&self, chunk_idx: u64) {
        let prev = self.shared.read_chunk_idx.swap(chunk_idx, Ordering::AcqRel);
        if prev != chunk_idx {
            self.shared.prefetch_notify.notify_one();
        }
    }

    fn read_chunk0_progressive(&self, offset: usize, buf: &mut [u8]) -> io::Result<usize> {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());

        loop {
            if self.shared.is_cancelled() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "audio stream cancelled",
                ));
            }

            // 1. Pinned 64 KiB header fast-path.
            if offset < HEADER_PIN_SIZE {
                if let Some(hdr) = state.header_pin.as_ref() {
                    if offset < hdr.len() {
                        let avail = (hdr.len() - offset).min(buf.len());
                        buf[..avail].copy_from_slice(&hdr[offset..offset + avail]);
                        return Ok(avail);
                    }
                }
            }

            // 2. Complete chunk 0 in LRU cache.
            if let Some(chunk) = state.get_chunk(0) {
                if offset >= chunk.len() {
                    return Ok(0);
                }
                let avail = (chunk.len() - offset).min(buf.len());
                buf[..avail].copy_from_slice(&chunk[offset..offset + avail]);
                return Ok(avail);
            }

            // 3. Progressive bytes already received for chunk 0 while HTTP body is still streaming!
            if offset < state.partial_chunk0.len() {
                let avail = (state.partial_chunk0.len() - offset).min(buf.len());
                buf[..avail].copy_from_slice(&state.partial_chunk0[offset..offset + avail]);
                return Ok(avail);
            }

            if let Some(total) = state.total_len {
                if (offset as u64) >= total {
                    return Ok(0);
                }
            }

            if !state.in_flight.contains(&0) {
                if let Some(err) = state.chunk_errors.remove(&0) {
                    return Err(io::Error::other(err));
                }

                state.in_flight.insert(0);
                let shared_clone = Arc::clone(&self.shared);
                self.shared.rt_handle.spawn(async move {
                    fetch_and_store_chunk(shared_clone, 0).await;
                });
            }

            let (guard, _) = self
                .shared
                .condvar
                .wait_timeout(state, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner());
            state = guard;
        }
    }

    fn ensure_chunk(&self, chunk_idx: u64) -> io::Result<Arc<Vec<u8>>> {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());

        loop {
            if self.shared.is_cancelled() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "audio stream cancelled",
                ));
            }

            if let Some(chunk) = state.get_chunk(chunk_idx) {
                return Ok(chunk);
            }

            if let Some(total) = state.total_len {
                if chunk_idx.saturating_mul(CHUNK_SIZE as u64) >= total {
                    return Ok(Arc::new(Vec::new()));
                }
            }

            if !state.in_flight.contains(&chunk_idx) {
                // If an earlier attempt recorded an error for this chunk, surface it and clear
                // so a subsequent retry can try again.
                if let Some(err) = state.chunk_errors.remove(&chunk_idx) {
                    return Err(io::Error::other(err));
                }

                state.in_flight.insert(chunk_idx);
                let shared_clone = Arc::clone(&self.shared);
                self.shared.rt_handle.spawn(async move {
                    fetch_and_store_chunk(shared_clone, chunk_idx).await;
                });
            }

            let (guard, _) = self
                .shared
                .condvar
                .wait_timeout(state, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner());
            state = guard;
        }
    }
}

impl Drop for ChunkedHttpSource {
    fn drop(&mut self) {
        self.shared.cancel();
    }
}

impl Read for ChunkedHttpSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.shared.is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "audio stream cancelled",
            ));
        }

        // Fast path: serve from the pinned 64 KiB header prefix without touching LRU slots.
        if self.pos < HEADER_PIN_SIZE as u64 {
            let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(total) = state.total_len {
                if self.pos >= total {
                    return Ok(0);
                }
            }
            if let Some(hdr) = state.header_pin.as_ref() {
                let offset = self.pos as usize;
                if offset < hdr.len() {
                    let avail = (hdr.len() - offset).min(buf.len());
                    buf[..avail].copy_from_slice(&hdr[offset..offset + avail]);
                    drop(state);
                    self.pos += avail as u64;
                    self.update_read_cursor(self.pos / CHUNK_SIZE as u64);
                    return Ok(avail);
                }
            }
        } else {
            let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(total) = state.total_len {
                if self.pos >= total {
                    return Ok(0);
                }
            }
        }

        let chunk_idx = self.pos / CHUNK_SIZE as u64;
        let offset_in_chunk = (self.pos % CHUNK_SIZE as u64) as usize;
        self.update_read_cursor(chunk_idx);

        // Progressive startup path for chunk 0: return initial bytes as soon as the first TCP
        // packets arrive instead of blocking until the entire 256 KiB chunk 0 finishes downloading.
        if chunk_idx == 0 {
            let n = self.read_chunk0_progressive(offset_in_chunk, buf)?;
            self.pos += n as u64;
            self.update_read_cursor(self.pos / CHUNK_SIZE as u64);
            return Ok(n);
        }

        let chunk = self.ensure_chunk(chunk_idx)?;
        if offset_in_chunk >= chunk.len() {
            return Ok(0);
        }

        let avail = (chunk.len() - offset_in_chunk).min(buf.len());
        buf[..avail].copy_from_slice(&chunk[offset_in_chunk..offset_in_chunk + avail]);
        self.pos += avail as u64;
        self.update_read_cursor(self.pos / CHUNK_SIZE as u64);
        Ok(avail)
    }
}

impl Seek for ChunkedHttpSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        if self.shared.is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "audio stream cancelled",
            ));
        }

        let new_pos: i128 = match pos {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::Current(delta) => self.pos as i128 + delta as i128,
            SeekFrom::End(delta) => {
                let mut total = self
                    .shared
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .total_len;
                if total.is_none() {
                    // Fetch chunk 0 to discover Content-Range / Content-Length.
                    let _ = self.ensure_chunk(0)?;
                    total = self
                        .shared
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .total_len;
                }
                let total = total.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "cannot seek from end: unknown content length",
                    )
                })?;
                total as i128 + delta as i128
            }
        };

        if new_pos < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot seek to a negative position",
            ));
        }

        self.pos = new_pos as u64;
        let chunk_idx = self.pos / CHUNK_SIZE as u64;
        self.shared
            .read_chunk_idx
            .store(chunk_idx, Ordering::Release);
        self.shared.prefetch_notify.notify_one();
        Ok(self.pos)
    }
}

impl MediaSource for ChunkedHttpSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .total_len
    }
}

async fn run_prefetcher(shared: Arc<StreamShared>) {
    loop {
        if shared.is_cancelled() {
            break;
        }

        let next_chunk = {
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            let base = shared.read_chunk_idx.load(Ordering::Acquire);
            let max_chunk = state
                .total_len
                .map(|len| shared.total_chunks(len))
                .unwrap_or(u64::MAX);

            let mut target = None;
            for offset in 0..=PREFETCH_AHEAD {
                let candidate = base.saturating_add(offset);
                if candidate >= max_chunk {
                    break;
                }
                if !state.chunks.contains_key(&candidate)
                    && !state.in_flight.contains(&candidate)
                    && !state.chunk_errors.contains_key(&candidate)
                {
                    state.in_flight.insert(candidate);
                    target = Some(candidate);
                    break;
                }
            }
            target
        };

        if let Some(chunk_idx) = next_chunk {
            fetch_and_store_chunk(Arc::clone(&shared), chunk_idx).await;
            continue;
        }

        // Everything in the ahead window is cached or EOF reached -> park at ~0% CPU.
        tokio::select! {
            biased;
            _ = shared.cancel_notify.notified() => break,
            _ = shared.prefetch_notify.notified() => {}
        }
    }
}

async fn fetch_and_store_chunk(shared: Arc<StreamShared>, chunk_idx: u64) {
    let _guard = InFlightGuard {
        shared: Arc::clone(&shared),
        chunk_idx,
    };

    if shared.is_cancelled() {
        return;
    }

    let result = tokio::select! {
        biased;
        _ = shared.cancel_notify.notified() => return,
        res = fetch_chunk_with_refresh(&shared, chunk_idx) => res,
    };

    if shared.is_cancelled() {
        return;
    }

    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    match result {
        Ok((bytes, discovered_total)) => {
            if let Some(total) = discovered_total {
                state.total_len = Some(total);
            }
            if !bytes.is_empty() {
                let cached = state.insert_chunk(chunk_idx, bytes);
                shared.buffered_bytes.store(cached, Ordering::Relaxed);
            } else {
                // Empty chunk at or beyond EOF; record empty slice only if total_len wasn't known.
                if state.total_len.is_none() {
                    state.total_len = Some(chunk_idx.saturating_mul(CHUNK_SIZE as u64));
                }
                state.chunk_errors.remove(&chunk_idx);
            }
        }
        Err(err) => {
            warn!(
                video_id = %shared.video_id,
                chunk_idx,
                error = %err,
                "failed to fetch audio chunk"
            );
            state.chunk_errors.insert(chunk_idx, err);
        }
    }
}

async fn fetch_chunk_with_refresh(
    shared: &Arc<StreamShared>,
    chunk_idx: u64,
) -> Result<(Vec<u8>, Option<u64>), String> {
    let mut refresh_attempts = 0usize;
    let mut transient_retries = 0usize;

    loop {
        if shared.is_cancelled() {
            return Err("stream cancelled".to_string());
        }

        let (url, user_agent, total_len) = {
            let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            (state.url.clone(), state.user_agent.clone(), state.total_len)
        };

        let start = chunk_idx.saturating_mul(CHUNK_SIZE as u64);
        if let Some(total) = total_len {
            if start >= total {
                return Ok((Vec::new(), Some(total)));
            }
        }
        let end = match total_len {
            Some(total) => (start + CHUNK_SIZE as u64 - 1).min(total.saturating_sub(1)),
            None => start + CHUNK_SIZE as u64 - 1,
        };

        let mut req = shared
            .http
            .get(&url)
            .header(RANGE, format!("bytes={start}-{end}"));
        if !user_agent.is_empty() {
            req = req.header(USER_AGENT, &user_agent);
        }

        let response = match req.send().await {
            Ok(resp) => resp,
            Err(err) => {
                if transient_retries < MAX_TRANSIENT_RETRIES && !shared.is_cancelled() {
                    transient_retries += 1;
                    let delay = Duration::from_millis(150 * transient_retries as u64);
                    tokio::time::sleep(delay).await;
                    continue;
                }
                return Err(format!("HTTP request failed: {err}"));
            }
        };

        let status = response.status();
        match status {
            StatusCode::PARTIAL_CONTENT => {
                let discovered_total = response
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_content_range_total);

                if chunk_idx == 0 {
                    // Stream chunk 0 progressively so Symphonia can probe headers and decode the
                    // first audio packets as soon as the first bytes arrive off the socket.
                    if let Some(total) = discovered_total {
                        let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                        state.total_len = Some(total);
                        state.partial_chunk0.clear();
                    } else {
                        let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                        state.partial_chunk0.clear();
                    }

                    let mut resp = response;
                    let mut bytes = Vec::with_capacity(CHUNK_SIZE);
                    let mut body_err: Option<reqwest::Error> = None;

                    loop {
                        let next_piece = tokio::select! {
                            biased;
                            _ = shared.cancel_notify.notified() => {
                                let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                                state.partial_chunk0.clear();
                                return Err("stream cancelled".to_string());
                            }
                            piece = resp.chunk() => piece,
                        };
                        match next_piece {
                            Ok(Some(piece)) => {
                                if !piece.is_empty() {
                                    bytes.extend_from_slice(&piece);
                                    let mut state =
                                        shared.state.lock().unwrap_or_else(|e| e.into_inner());
                                    state.partial_chunk0.extend_from_slice(&piece);
                                    let partial_len = state.partial_chunk0.len();
                                    let cur_cached = state.cached_bytes.max(partial_len);
                                    shared.buffered_bytes.store(cur_cached, Ordering::Relaxed);
                                    drop(state);
                                    shared.condvar.notify_all();
                                }
                            }
                            Ok(None) => break,
                            Err(err) => {
                                body_err = Some(err);
                                break;
                            }
                        }
                    }

                    if let Some(err) = body_err {
                        {
                            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                            state.partial_chunk0.clear();
                        }
                        if transient_retries < MAX_TRANSIENT_RETRIES && !shared.is_cancelled() {
                            transient_retries += 1;
                            tokio::time::sleep(Duration::from_millis(
                                150 * transient_retries as u64,
                            ))
                            .await;
                            continue;
                        }
                        return Err(format!("HTTP body read failed: {err}"));
                    }

                    return Ok((bytes, discovered_total));
                }

                let bytes = match response.bytes().await {
                    Ok(b) => b.to_vec(),
                    Err(err) => {
                        if transient_retries < MAX_TRANSIENT_RETRIES && !shared.is_cancelled() {
                            transient_retries += 1;
                            tokio::time::sleep(Duration::from_millis(
                                150 * transient_retries as u64,
                            ))
                            .await;
                            continue;
                        }
                        return Err(format!("HTTP body read failed: {err}"));
                    }
                };
                return Ok((bytes, discovered_total));
            }
            StatusCode::OK => {
                let header_len = response
                    .headers()
                    .get(CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok());

                let body = match response.bytes().await {
                    Ok(b) => b,
                    Err(err) => return Err(format!("HTTP 200 body read failed: {err}")),
                };

                let total = header_len.unwrap_or(body.len() as u64);
                let start_usize = start as usize;
                if start_usize >= body.len() {
                    return Ok((Vec::new(), Some(total)));
                }
                let slice_end = (start_usize + CHUNK_SIZE).min(body.len());
                return Ok((body[start_usize..slice_end].to_vec(), Some(total)));
            }
            StatusCode::RANGE_NOT_SATISFIABLE => {
                let discovered_total = response
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_content_range_total);
                return Ok((Vec::new(), discovered_total));
            }
            StatusCode::FORBIDDEN | StatusCode::GONE => {
                if refresh_attempts >= MAX_REFRESH_ATTEMPTS {
                    return Err(format!(
                        "stream returned HTTP {} after {} refresh attempts",
                        status.as_u16(),
                        refresh_attempts
                    ));
                }
                refresh_attempts += 1;
                debug!(
                    video_id = %shared.video_id,
                    status = status.as_u16(),
                    chunk_idx,
                    attempt = refresh_attempts,
                    "stream URL expired/forbidden; refreshing via StreamResolver"
                );
                refresh_stream_url(shared, &url).await?;
                continue;
            }
            s if s.is_server_error() || s == StatusCode::TOO_MANY_REQUESTS => {
                if transient_retries < MAX_TRANSIENT_RETRIES && !shared.is_cancelled() {
                    transient_retries += 1;
                    tokio::time::sleep(Duration::from_millis(200 * transient_retries as u64)).await;
                    continue;
                }
                return Err(format!("HTTP {} fetching audio chunk", s.as_u16()));
            }
            other => {
                return Err(format!("unexpected HTTP {} fetching audio chunk", other.as_u16()));
            }
        }
    }
}

async fn refresh_stream_url(shared: &Arc<StreamShared>, failed_url: &str) -> Result<(), String> {
    let _refresh_guard = shared.refresh_lock.lock().await;

    // If a sibling task already refreshed the URL, avoid redundant resolve calls.
    {
        let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.url != failed_url {
            return Ok(());
        }
    }

    let refreshed = shared
        .resolver
        .resolve_stream(&shared.video_id, true)
        .await
        .map_err(|e| format!("stream refresh failed: {e}"))?;

    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    state.url = refreshed.url;
    if !refreshed.user_agent.is_empty() {
        state.user_agent = refreshed.user_agent;
    }
    if let Some(len) = refreshed.content_length {
        state.total_len = Some(len);
    }
    Ok(())
}

/// Parses the total byte length from an HTTP `Content-Range` header value.
///
/// Examples:
/// - `bytes 0-262143/4194304` -> `Some(4194304)`
/// - `bytes */4194304` -> `Some(4194304)`
/// - `bytes 0-262143/*` -> `None`
pub(crate) fn parse_content_range_total(header_val: &str) -> Option<u64> {
    let (_, total_part) = header_val.split_once('/')?;
    let trimmed = total_part.trim();
    if trimmed == "*" {
        return None;
    }
    trimmed.parse::<u64>().ok()
}

/// Builds a tuned `reqwest::Client` for `googlevideo.com` range requests.
pub fn build_stream_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .tcp_nodelay(true)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(4)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use ytm_core::YtmError;

    struct MockResolver {
        refreshed_url: String,
        refreshed_ua: String,
        content_length: u64,
        refresh_calls: Arc<AtomicUsize>,
    }

    impl StreamResolver for MockResolver {
        fn resolve_stream<'a>(
            &'a self,
            _video_id: &'a str,
            force_refresh: bool,
        ) -> Pin<Box<dyn Future<Output = Result<AudioStreamInfo, YtmError>> + Send + 'a>> {
            assert!(
                force_refresh,
                "ChunkedHttpSource should only call resolver with force_refresh=true"
            );
            self.refresh_calls.fetch_add(1, Ordering::SeqCst);
            let info = AudioStreamInfo {
                url: self.refreshed_url.clone(),
                user_agent: self.refreshed_ua.clone(),
                mime_type: "audio/mp4".to_string(),
                itag: 140,
                content_length: Some(self.content_length),
                duration_ms: Some(120_000),
                bitrate: Some(128_000),
                init_range: Some((0, 740)),
                index_range: Some((741, 1200)),
                client_name: "VISIONOS".to_string(),
            };
            Box::pin(async move { Ok(info) })
        }
    }

    fn build_deterministic_payload(len: usize) -> Vec<u8> {
        let mut data = vec![0u8; len];
        for (i, byte) in data.iter_mut().enumerate() {
            // Mix chunk index and offset so every byte is unique across chunks.
            let chunk = (i / CHUNK_SIZE) as u8;
            let off = (i % 251) as u8;
            *byte = chunk.wrapping_mul(31).wrapping_add(off);
        }
        data
    }

    struct MockHttpServer {
        base_url: String,
        request_count: Arc<AtomicUsize>,
        seen_user_agents: Arc<Mutex<Vec<String>>>,
        handle: tokio::task::JoinHandle<()>,
    }

    impl Drop for MockHttpServer {
        fn drop(&mut self) {
            self.handle.abort();
        }
    }

    async fn spawn_mock_range_server(payload: Arc<Vec<u8>>) -> MockHttpServer {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local tcp listener");
        let addr = listener.local_addr().expect("local addr");
        let request_count = Arc::new(AtomicUsize::new(0));
        let seen_user_agents = Arc::new(Mutex::new(Vec::<String>::new()));

        let req_count_bg = Arc::clone(&request_count);
        let ua_bg = Arc::clone(&seen_user_agents);

        let handle = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let payload = Arc::clone(&payload);
                let req_count = Arc::clone(&req_count_bg);
                let uas = Arc::clone(&ua_bg);

                tokio::spawn(async move {
                    let mut raw = Vec::with_capacity(1024);
                    let mut tmp = [0u8; 512];
                    loop {
                        let n = match socket.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        raw.extend_from_slice(&tmp[..n]);
                        if raw.windows(4).any(|w| w == b"\r\n\r\n") || raw.len() > 16_384 {
                            break;
                        }
                    }

                    req_count.fetch_add(1, Ordering::SeqCst);

                    let req_str = String::from_utf8_lossy(&raw);
                    let mut lines = req_str.lines();
                    let first_line = lines.next().unwrap_or("");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("/");

                    let mut range_hdr: Option<(u64, u64)> = None;
                    for line in lines {
                        if let Some((name, val)) = line.split_once(':') {
                            let lower = name.trim().to_ascii_lowercase();
                            let val = val.trim();
                            if lower == "user-agent" {
                                uas.lock().unwrap().push(val.to_string());
                            } else if lower == "range" {
                                if let Some(spec) = val.strip_prefix("bytes=") {
                                    if let Some((s, e)) = spec.split_once('-') {
                                        if let (Ok(start), Ok(end)) =
                                            (s.parse::<u64>(), e.parse::<u64>())
                                        {
                                            range_hdr = Some((start, end));
                                        }
                                    }
                                }
                            }
                        }
                    }

                    let total = payload.len() as u64;
                    let (start, end) = range_hdr.unwrap_or((0, total.saturating_sub(1)));

                    // Simulate expired URL returning 403 / 410 past chunk 0.
                    if path == "/expired403" && start >= CHUNK_SIZE as u64 {
                        let resp =
                            "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = socket.write_all(resp.as_bytes()).await;
                        return;
                    }
                    if path == "/expired410" && start >= CHUNK_SIZE as u64 {
                        let resp =
                            "HTTP/1.1 410 Gone\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = socket.write_all(resp.as_bytes()).await;
                        return;
                    }

                    if start >= total {
                        let resp = format!(
                            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                        return;
                    }

                    let clamped_end = end.min(total - 1);
                    let slice = &payload[start as usize..=clamped_end as usize];
                    let header = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{clamped_end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        slice.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(slice).await;
                });
            }
        });

        MockHttpServer {
            base_url: format!("http://{addr}"),
            request_count,
            seen_user_agents,
            handle,
        }
    }

    #[test]
    fn parses_content_range_headers() {
        assert_eq!(
            parse_content_range_total("bytes 0-262143/4194304"),
            Some(4_194_304)
        );
        assert_eq!(parse_content_range_total("bytes */987654"), Some(987_654));
        assert_eq!(parse_content_range_total("bytes 0-100/*"), None);
        assert_eq!(parse_content_range_total("invalid"), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lru_cache_eviction_header_pin_range_and_seek() {
        // 38 chunks = 9.5 MiB (> 8 MiB / 32-slot LRU cap!)
        let total_len = CHUNK_SIZE * 38;
        let payload = Arc::new(build_deterministic_payload(total_len));
        let server = spawn_mock_range_server(Arc::clone(&payload)).await;

        let refresh_calls = Arc::new(AtomicUsize::new(0));
        let resolver: Arc<dyn StreamResolver> = Arc::new(MockResolver {
            refreshed_url: format!("{}/fresh", server.base_url),
            refreshed_ua: "RefreshedUA/1.0".to_string(),
            content_length: total_len as u64,
            refresh_calls,
        });

        let expected_ua = "YtmFastVisionOS/1.02".to_string();
        let stream_info = AudioStreamInfo {
            url: format!("{}/audio", server.base_url),
            user_agent: expected_ua.clone(),
            mime_type: "audio/mp4".to_string(),
            itag: 140,
            content_length: Some(total_len as u64),
            duration_ms: Some(180_000),
            bitrate: Some(128_000),
            init_range: Some((0, 740)),
            index_range: Some((741, 1400)),
            client_name: "VISIONOS".to_string(),
        };

        let buffered_bytes = Arc::new(AtomicUsize::new(0));
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut source = ChunkedHttpSource::new(
            Handle::current(),
            build_stream_http_client(),
            resolver,
            "vid_lru_test".to_string(),
            stream_info,
            Arc::clone(&buffered_bytes),
            Arc::clone(&cancelled),
        );

        let payload_clone = Arc::clone(&payload);
        let buffered_clone = Arc::clone(&buffered_bytes);
        let req_count = Arc::clone(&server.request_count);

        // Run synchronous Read + Seek off the tokio worker thread, just like the real decoder thread.
        let mut source = tokio::task::spawn_blocking(move || {
            let mut full_read = Vec::with_capacity(total_len);
            let mut scratch = vec![0u8; 64 * 1024];
            loop {
                let n = source.read(&mut scratch).expect("sequential read");
                if n == 0 {
                    break;
                }
                full_read.extend_from_slice(&scratch[..n]);

                // Strict invariant: LRU cache NEVER exceeds 32 slots / 8 MiB!
                assert!(source.cached_chunk_count() <= MAX_CACHED_CHUNKS);
                assert!(buffered_clone.load(Ordering::Relaxed) <= MAX_CACHE_BYTES);
            }

            assert_eq!(full_read.len(), payload_clone.len());
            assert_eq!(full_read, *payload_clone);
            assert_eq!(source.cached_chunk_count(), MAX_CACHED_CHUNKS);
            assert_eq!(buffered_clone.load(Ordering::Relaxed), MAX_CACHE_BYTES);
            assert!(source.has_pinned_header());

            // Chunk 0 was evicted by reading 38 chunks, yet seeking back into the 64 KiB pinned
            // header must serve exact bytes with ZERO extra network requests.
            let requests_before_header_seek = req_count.load(Ordering::SeqCst);
            let pos = source.seek(SeekFrom::Start(0)).expect("seek to start");
            assert_eq!(pos, 0);
            let mut header_buf = vec![0u8; HEADER_PIN_SIZE];
            source
                .read_exact(&mut header_buf)
                .expect("read pinned header");
            assert_eq!(header_buf, payload_clone[..HEADER_PIN_SIZE]);
            assert_eq!(
                req_count.load(Ordering::SeqCst),
                requests_before_header_seek,
                "pinned 64 KiB header read must not issue any HTTP request"
            );

            // Verify SeekFrom::End and SeekFrom::Current accuracy.
            let tail_pos = source.seek(SeekFrom::End(-1024)).expect("seek from end");
            assert_eq!(tail_pos, (total_len - 1024) as u64);
            let mut tail = vec![0u8; 1024];
            source.read_exact(&mut tail).expect("read tail");
            assert_eq!(tail, payload_clone[total_len - 1024..]);

            let back_pos = source.seek(SeekFrom::Current(-512)).expect("seek current");
            assert_eq!(back_pos, (total_len - 512) as u64);
            let mut half_tail = vec![0u8; 512];
            source.read_exact(&mut half_tail).expect("read half tail");
            assert_eq!(half_tail, payload_clone[total_len - 512..]);

            source
        })
        .await
        .expect("blocking read/seek task");

        // Verify User-Agent header was sent on all range requests.
        let uas = server.seen_user_agents.lock().unwrap().clone();
        assert!(!uas.is_empty());
        assert!(uas.iter().all(|ua| ua == &expected_ua));

        // Verify instant cancellation unblocks/errors subsequent reads immediately.
        source.cancel();
        let mut byte = [0u8; 1];
        let err = source.read(&mut byte).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refreshes_stream_url_on_http_403_and_resumes_seamlessly() {
        let total_len = CHUNK_SIZE * 3 + 12_345;
        let payload = Arc::new(build_deterministic_payload(total_len));
        let server = spawn_mock_range_server(Arc::clone(&payload)).await;

        let refresh_calls = Arc::new(AtomicUsize::new(0));
        let refreshed_url = format!("{}/fresh_after_403", server.base_url);
        let refreshed_ua = "RefreshedVisionOS/2.0".to_string();

        let resolver: Arc<dyn StreamResolver> = Arc::new(MockResolver {
            refreshed_url: refreshed_url.clone(),
            refreshed_ua: refreshed_ua.clone(),
            content_length: total_len as u64,
            refresh_calls: Arc::clone(&refresh_calls),
        });

        let stream_info = AudioStreamInfo {
            url: format!("{}/expired403", server.base_url),
            user_agent: "InitialVisionOS/1.0".to_string(),
            mime_type: "audio/mp4".to_string(),
            itag: 140,
            content_length: Some(total_len as u64),
            duration_ms: Some(30_000),
            bitrate: Some(128_000),
            init_range: None,
            index_range: None,
            client_name: "VISIONOS".to_string(),
        };

        let buffered_bytes = Arc::new(AtomicUsize::new(0));
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut source = ChunkedHttpSource::new(
            Handle::current(),
            build_stream_http_client(),
            resolver,
            "vid_403_test".to_string(),
            stream_info,
            buffered_bytes,
            cancelled,
        );

        let payload_clone = Arc::clone(&payload);
        let source = tokio::task::spawn_blocking(move || {
            let mut out = Vec::with_capacity(total_len);
            source.read_to_end(&mut out).expect("read across 403 refresh");
            assert_eq!(out.len(), payload_clone.len());
            assert_eq!(out, *payload_clone);
            source
        })
        .await
        .expect("blocking task");

        assert_eq!(
            refresh_calls.load(Ordering::SeqCst),
            1,
            "concurrent 403s must deduplicate to a single StreamResolver refresh"
        );
        assert_eq!(source.current_url(), refreshed_url);

        let uas = server.seen_user_agents.lock().unwrap().clone();
        assert!(
            uas.iter().any(|ua| ua == &refreshed_ua),
            "refreshed User-Agent must be used on resumed Range requests"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn decodes_and_seeks_mp4_over_chunked_http_source_with_410_refresh() {
        // 2 seconds of stereo 44.1 kHz PCM in an ISO-BMFF MP4 (~353 KB -> spans 2 chunks,
        // so chunk 1 hits /expired410 and seamlessly refreshes before decoding completes!).
        let sample_rate = 44_100u32;
        let total_frames = (sample_rate * 2) as usize;
        let mut frames = Vec::with_capacity(total_frames);
        for i in 0..total_frames {
            let v: i16 = if i < total_frames / 2 { 6_000 } else { -10_000 };
            frames.push([v, -v]);
        }
        let mp4 = Arc::new(crate::decoder::tests::build_pcm16_mp4(sample_rate, 2, &frames));
        assert!(mp4.len() > CHUNK_SIZE);

        let server = spawn_mock_range_server(Arc::clone(&mp4)).await;
        let refresh_calls = Arc::new(AtomicUsize::new(0));
        let resolver: Arc<dyn StreamResolver> = Arc::new(MockResolver {
            refreshed_url: format!("{}/fresh_mp4", server.base_url),
            refreshed_ua: "YtmFastRefreshed/1.0".to_string(),
            content_length: mp4.len() as u64,
            refresh_calls: Arc::clone(&refresh_calls),
        });

        let info = AudioStreamInfo {
            url: format!("{}/expired410", server.base_url),
            user_agent: "YtmFastInitial/1.0".to_string(),
            mime_type: "audio/mp4; codecs=\"mp4a.40.2\"".to_string(),
            itag: 140,
            content_length: Some(mp4.len() as u64),
            duration_ms: Some(2_000),
            bitrate: None,
            init_range: None,
            index_range: None,
            client_name: "VISIONOS".to_string(),
        };

        let buffered = Arc::new(AtomicUsize::new(0));
        let cancelled = Arc::new(AtomicBool::new(false));
        let source = ChunkedHttpSource::new(
            Handle::current(),
            build_stream_http_client(),
            resolver,
            "vid_e2e_mp4".to_string(),
            info,
            Arc::clone(&buffered),
            cancelled,
        );

        let decoded_samples = tokio::task::spawn_blocking(move || {
            let mut decoder =
                crate::decoder::AudioDecoder::open(Box::new(source), Some("audio/mp4"))
                    .expect("open mp4 over ChunkedHttpSource");
            assert_eq!(decoder.sample_rate(), sample_rate);
            assert_eq!(decoder.duration_ms(), Some(2_000));

            let mut total_samples = 0usize;
            let mut buf = Vec::new();
            while decoder.decode_next_stereo(&mut buf).expect("decode chunk") {
                total_samples += buf.len();
            }

            // Seek back to 1.2s (second half) and confirm negative left sample.
            let actual = decoder.seek_ms(1_200).expect("seek over HTTP");
            assert!((1_100..=1_300).contains(&actual), "actual={actual}");
            assert!(decoder.decode_next_stereo(&mut buf).expect("decode post-seek"));
            assert!((buf[0] - (-10_000.0 / 32_768.0)).abs() < 0.001);
            total_samples
        })
        .await
        .expect("e2e decode task");

        assert_eq!(decoded_samples, total_frames * 2);
        assert_eq!(refresh_calls.load(Ordering::SeqCst), 1);
        assert!(buffered.load(Ordering::Relaxed) > 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn progressive_chunk0_serves_initial_bytes_before_full_chunk_completes() {
        // Server immediately sends the first 16 KiB of chunk 0, then pauses 350ms before
        // sending the remaining 240 KiB. Progressive startup must unblock initial Read
        // immediately (< 200ms) instead of waiting for the full 256 KiB chunk 0.
        let payload = Arc::new(build_deterministic_payload(CHUNK_SIZE));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        let payload_srv = Arc::clone(&payload);
        let srv_handle = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let data = Arc::clone(&payload_srv);
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut tmp = [0u8; 512];
                    loop {
                        let Ok(n) = socket.read(&mut tmp).await else { return };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                        if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let total = data.len();
                    let header = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{total}\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n",
                        total - 1
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(&data[..16_384]).await;
                    let _ = socket.flush().await;
                    tokio::time::sleep(Duration::from_millis(350)).await;
                    let _ = socket.write_all(&data[16_384..]).await;
                });
            }
        });

        let resolver: Arc<dyn StreamResolver> = Arc::new(MockResolver {
            refreshed_url: format!("http://{addr}/fresh"),
            refreshed_ua: "UA".into(),
            content_length: CHUNK_SIZE as u64,
            refresh_calls: Arc::new(AtomicUsize::new(0)),
        });
        let info = AudioStreamInfo {
            url: format!("http://{addr}/slow_chunk0"),
            user_agent: "UA".into(),
            mime_type: "audio/mp4".into(),
            itag: 140,
            content_length: Some(CHUNK_SIZE as u64),
            duration_ms: Some(10_000),
            bitrate: Some(128_000),
            init_range: Some((0, 740)),
            index_range: Some((741, 1400)),
            client_name: "WEB_REMIX".into(),
        };

        let buffered = Arc::new(AtomicUsize::new(0));
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut source = ChunkedHttpSource::new(
            Handle::current(),
            build_stream_http_client(),
            resolver,
            "vid_prog".into(),
            info,
            buffered,
            cancelled,
        );

        let payload_check = Arc::clone(&payload);
        let (first_read_elapsed, full_bytes) = tokio::task::spawn_blocking(move || {
            let t0 = std::time::Instant::now();
            let mut first_buf = vec![0u8; 4096];
            source.read_exact(&mut first_buf).expect("progressive first read");
            let first_elapsed = t0.elapsed();
            assert_eq!(first_buf, payload_check[..4096]);

            let mut rest = Vec::new();
            source.read_to_end(&mut rest).expect("read remaining chunk 0");
            let mut combined = first_buf;
            combined.extend_from_slice(&rest);
            assert!(source.has_pinned_header());
            (first_elapsed, combined)
        })
        .await
        .expect("blocking progressive read");

        srv_handle.abort();
        assert!(
            first_read_elapsed < Duration::from_millis(250),
            "first read should unblock before the 350ms slow tail, took {:?}",
            first_read_elapsed
        );
        assert_eq!(full_bytes, *payload);
    }
}

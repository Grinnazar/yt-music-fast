use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rand::seq::SliceRandom;
use rtrb::RingBuffer;
use tokio::runtime::Handle;
use tokio::sync::{broadcast, mpsc, watch, Notify};
use tokio::task::JoinHandle as TokioJoinHandle;
use tracing::{debug, info, warn};
use ytm_core::{
    AudioCommand, AudioEvent, AudioStreamInfo, PlaybackSnapshot, PlaybackStatus, RepeatMode,
    StreamResolver, Track,
};

use crate::decoder::{ring_buffer_capacity_samples, AudioDecoder};
use crate::media_controls::OsMediaControls;
use crate::output::{AudioOutput, PlaybackClock};
use crate::stream::{build_stream_http_client, ChunkedHttpSource};

const NO_PENDING_SEEK: u64 = u64::MAX;
/// Threshold above which `Prev` restarts the current track instead of stepping backwards.
pub const PREV_RESTART_THRESHOLD_MS: u64 = 3_000;
/// Live snapshot update cadence while actively playing (~4 Hz; 0 Hz when paused/stopped).
const PLAYING_TICK_INTERVAL: Duration = Duration::from_millis(250);

/// Result of pressing `Prev` against the queue state machine.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PrevAction {
    RestartCurrent,
    SwitchTrack(Track),
    None,
}

/// Pure, deterministic-testable playback queue / shuffle / repeat state machine.
#[derive(Debug, Clone, Default)]
pub(crate) struct QueueState {
    pub queue: Vec<Track>,
    pub current_index: Option<usize>,
    pub shuffle: bool,
    shuffle_order: Vec<usize>,
    shuffle_pos: usize,
    pub repeat: RepeatMode,
}

impl QueueState {
    pub fn current_track(&self) -> Option<&Track> {
        self.current_index.and_then(|idx| self.queue.get(idx))
    }

    pub fn play_track(&mut self, track: Track, queue: Vec<Track>, index: usize) -> Track {
        if queue.is_empty() {
            self.queue = vec![track.clone()];
            self.current_index = Some(0);
        } else {
            self.queue = queue;
            let idx = index.min(self.queue.len() - 1);
            if self.queue[idx].video_id == track.video_id {
                self.queue[idx] = track.clone();
            }
            self.current_index = Some(idx);
        }

        if self.shuffle {
            self.rebuild_shuffle(self.current_index);
        }

        self.current_track().cloned().unwrap_or(track)
    }

    pub fn play_queue_index(&mut self, idx: usize) -> Option<Track> {
        if idx >= self.queue.len() {
            return None;
        }
        self.current_index = Some(idx);
        if self.shuffle {
            if let Some(pos) = self.shuffle_order.iter().position(|&i| i == idx) {
                self.shuffle_pos = pos;
            } else {
                self.rebuild_shuffle(Some(idx));
            }
        }
        self.queue.get(idx).cloned()
    }

    pub fn enqueue(&mut self, track: Track) {
        let new_idx = self.queue.len();
        self.queue.push(track);
        if self.shuffle {
            if self.shuffle_order.len() + 1 != self.queue.len() {
                self.rebuild_shuffle(self.current_index);
            } else if self.current_index.is_some() {
                let lo = (self.shuffle_pos + 1).min(self.shuffle_order.len());
                let hi = self.shuffle_order.len();
                let insert_at = if lo >= hi {
                    hi
                } else {
                    use rand::Rng;
                    rand::rng().random_range(lo..=hi)
                };
                self.shuffle_order.insert(insert_at, new_idx);
            } else {
                self.shuffle_order.push(new_idx);
            }
        }
    }

    pub fn play_next(&mut self, track: Track) {
        let Some(cur) = self.current_index else {
            self.enqueue(track);
            return;
        };
        if self.queue.is_empty() {
            self.enqueue(track);
            return;
        }

        let insert_idx = (cur + 1).min(self.queue.len());
        self.queue.insert(insert_idx, track);

        if self.shuffle {
            if self.shuffle_order.len() + 1 != self.queue.len() {
                self.rebuild_shuffle(self.current_index);
            } else {
                for slot in &mut self.shuffle_order {
                    if *slot >= insert_idx {
                        *slot += 1;
                    }
                }
                let pos = (self.shuffle_pos + 1).min(self.shuffle_order.len());
                self.shuffle_order.insert(pos, insert_idx);
            }
        }
    }

    pub fn toggle_shuffle(&mut self) -> bool {
        self.shuffle = !self.shuffle;
        if self.shuffle {
            self.rebuild_shuffle(self.current_index);
        } else {
            self.shuffle_order.clear();
            self.shuffle_pos = 0;
        }
        self.shuffle
    }

    pub fn cycle_repeat(&mut self) -> RepeatMode {
        self.repeat = self.repeat.next();
        self.repeat
    }

    pub fn clear(&mut self) {
        self.queue.clear();
        self.current_index = None;
        self.shuffle_order.clear();
        self.shuffle_pos = 0;
    }

    pub fn update_track_meta(&mut self, updated: &Track) {
        for item in &mut self.queue {
            if item.video_id == updated.video_id {
                *item = updated.clone();
            }
        }
    }

    /// Non-mutating peek of the upcoming track to proactively prefetch its stream URL.
    ///
    /// Returns `None` when there is no distinct next track (e.g. end of queue with `RepeatMode::Off`
    /// or `RepeatMode::One` repeating the current track).
    pub fn peek_next_track(&self) -> Option<Track> {
        if self.queue.is_empty() {
            return None;
        }
        let current_vid = self.current_track().map(|t| t.video_id.as_str());

        let candidate = if self.shuffle {
            if self.shuffle_order.len() != self.queue.len() {
                None
            } else if self.current_index.is_none() {
                self.shuffle_order.first().and_then(|&i| self.queue.get(i))
            } else if self.shuffle_pos + 1 < self.shuffle_order.len() {
                let idx = self.shuffle_order[self.shuffle_pos + 1];
                self.queue.get(idx)
            } else if self.repeat == RepeatMode::All {
                self.shuffle_order.first().and_then(|&i| self.queue.get(i))
            } else {
                None
            }
        } else {
            match self.current_index {
                None => self.queue.first(),
                Some(cur) if cur + 1 < self.queue.len() => self.queue.get(cur + 1),
                Some(_) if self.repeat == RepeatMode::All => self.queue.first(),
                Some(_) => None,
            }
        };

        candidate
            .filter(|t| Some(t.video_id.as_str()) != current_vid)
            .cloned()
    }

    pub fn next_track(&mut self, is_auto_eof: bool) -> Option<Track> {
        if self.queue.is_empty() {
            return None;
        }

        if is_auto_eof && self.repeat == RepeatMode::One {
            if let Some(cur) = self.current_index {
                return self.queue.get(cur).cloned();
            }
        }

        if self.shuffle {
            self.ensure_shuffle_valid();
            if self.current_index.is_none() {
                self.shuffle_pos = 0;
                let idx = *self.shuffle_order.first()?;
                self.current_index = Some(idx);
                return self.queue.get(idx).cloned();
            }

            if self.shuffle_pos + 1 < self.shuffle_order.len() {
                self.shuffle_pos += 1;
                let idx = self.shuffle_order[self.shuffle_pos];
                self.current_index = Some(idx);
                return self.queue.get(idx).cloned();
            }

            if self.repeat == RepeatMode::All {
                let last_played = self.current_index;
                self.rebuild_shuffle(None);
                // Avoid playing the exact same song twice across shuffle wrap when possible.
                if self.shuffle_order.len() > 1 && self.shuffle_order.first().copied() == last_played
                {
                    let last = self.shuffle_order.len() - 1;
                    self.shuffle_order.swap(0, last);
                }
                self.shuffle_pos = 0;
                let idx = *self.shuffle_order.first()?;
                self.current_index = Some(idx);
                return self.queue.get(idx).cloned();
            }

            return None;
        }

        match self.current_index {
            None => {
                self.current_index = Some(0);
                self.queue.first().cloned()
            }
            Some(cur) if cur + 1 < self.queue.len() => {
                self.current_index = Some(cur + 1);
                self.queue.get(cur + 1).cloned()
            }
            Some(_) => {
                if self.repeat == RepeatMode::All {
                    self.current_index = Some(0);
                    self.queue.first().cloned()
                } else {
                    None
                }
            }
        }
    }

    pub fn prev_action(&mut self, position_ms: u64) -> PrevAction {
        if self.queue.is_empty() || self.current_index.is_none() {
            return PrevAction::None;
        }

        if position_ms > PREV_RESTART_THRESHOLD_MS {
            return PrevAction::RestartCurrent;
        }

        if self.shuffle {
            self.ensure_shuffle_valid();
            if self.shuffle_pos > 0 {
                self.shuffle_pos -= 1;
                let idx = self.shuffle_order[self.shuffle_pos];
                self.current_index = Some(idx);
                if let Some(track) = self.queue.get(idx).cloned() {
                    return PrevAction::SwitchTrack(track);
                }
            } else if self.repeat == RepeatMode::All && self.shuffle_order.len() > 1 {
                self.shuffle_pos = self.shuffle_order.len() - 1;
                let idx = self.shuffle_order[self.shuffle_pos];
                self.current_index = Some(idx);
                if let Some(track) = self.queue.get(idx).cloned() {
                    return PrevAction::SwitchTrack(track);
                }
            }
            return PrevAction::RestartCurrent;
        }

        let cur = self.current_index.unwrap_or(0);
        if cur > 0 {
            self.current_index = Some(cur - 1);
            if let Some(track) = self.queue.get(cur - 1).cloned() {
                return PrevAction::SwitchTrack(track);
            }
        } else if self.repeat == RepeatMode::All && self.queue.len() > 1 {
            let last = self.queue.len() - 1;
            self.current_index = Some(last);
            if let Some(track) = self.queue.get(last).cloned() {
                return PrevAction::SwitchTrack(track);
            }
        }

        PrevAction::RestartCurrent
    }

    fn ensure_shuffle_valid(&mut self) {
        if self.shuffle_order.len() != self.queue.len() {
            self.rebuild_shuffle(self.current_index);
        }
    }

    fn rebuild_shuffle(&mut self, pin_first: Option<usize>) {
        let len = self.queue.len();
        self.shuffle_order.clear();
        self.shuffle_pos = 0;
        if len == 0 {
            return;
        }

        let mut rest: Vec<usize> = (0..len).filter(|&i| Some(i) != pin_first).collect();
        rest.shuffle(&mut rand::rng());

        if let Some(first) = pin_first.filter(|&i| i < len) {
            self.shuffle_order.push(first);
        }
        self.shuffle_order.extend(rest);
    }
}

enum InternalMsg {
    TrackReady {
        generation: u64,
        video_id: String,
        decoder: Box<AudioDecoder>,
        primed_pcm: Vec<f32>,
        primed_eof: bool,
        stream_info: Box<AudioStreamInfo>,
        buffered_bytes: Arc<AtomicUsize>,
        stream_cancelled: Arc<AtomicBool>,
        started_at: Instant,
        resolve_ms: u64,
        decoder_open_ms: u64,
        prime_ms: u64,
    },
    TrackLoadFailed {
        generation: u64,
        error: String,
    },
    SeekCompleted {
        generation: u64,
        actual_ms: u64,
    },
    DecodeFailed {
        generation: u64,
        error: String,
    },
}

struct ActiveSession {
    generation: u64,
    clock: Arc<PlaybackClock>,
    buffered_bytes: Arc<AtomicUsize>,
    stream_cancelled: Arc<AtomicBool>,
    pending_seek_ms: Arc<AtomicU64>,
    output: Option<AudioOutput>,
    decoder_thread: Option<JoinHandle<()>>,
}

impl ActiveSession {
    fn signal_stop_immediate(&self) {
        self.stream_cancelled.store(true, Ordering::Release);
        self.clock.request_stop();
    }

    fn stop_blocking(mut self) {
        self.signal_stop_immediate();
        if let Some(output) = self.output.take() {
            output.stop();
        }
        if let Some(handle) = self.decoder_thread.take() {
            let _ = handle.join();
        }
    }

    fn pause(&self) {
        self.clock.set_paused(true);
        if let Some(ref output) = self.output {
            output.pause();
        }
    }

    fn resume(&self) {
        self.clock.set_paused(false);
        if let Some(ref output) = self.output {
            output.resume();
        }
    }

    fn seek(&self, target_ms: u64) {
        self.pending_seek_ms.store(target_ms, Ordering::Release);
        self.clock.notify_decoder();
    }

    fn set_volume(&self, vol: f32) {
        self.clock.set_volume(vol);
    }

    fn set_muted(&self, muted: bool) {
        self.clock.set_muted(muted);
    }
}

pub(crate) struct EngineActor {
    rt_handle: Handle,
    resolver: Arc<dyn StreamResolver>,
    http: reqwest::Client,
    cmd_rx: mpsc::UnboundedReceiver<AudioCommand>,
    internal_tx: mpsc::UnboundedSender<InternalMsg>,
    internal_rx: mpsc::UnboundedReceiver<InternalMsg>,
    snapshot_tx: watch::Sender<PlaybackSnapshot>,
    event_tx: broadcast::Sender<AudioEvent>,
    media_controls: OsMediaControls,

    queue: QueueState,
    snapshot: PlaybackSnapshot,
    generation: u64,
    start_paused: bool,
    load_task: Option<TokioJoinHandle<()>>,
    load_cancel: Option<Arc<AtomicBool>>,
    prefetch_task: Option<TokioJoinHandle<()>>,
    prefetched_video_id: Option<String>,
    reusable_output: Option<AudioOutput>,
    active_session: Option<ActiveSession>,
    finished_notify: Arc<Notify>,
}

impl EngineActor {
    pub(crate) fn new(
        rt_handle: Handle,
        resolver: Arc<dyn StreamResolver>,
        cmd_rx: mpsc::UnboundedReceiver<AudioCommand>,
        snapshot_tx: watch::Sender<PlaybackSnapshot>,
        event_tx: broadcast::Sender<AudioEvent>,
        media_controls: OsMediaControls,
    ) -> Self {
        let (internal_tx, internal_rx) = mpsc::unbounded_channel();
        Self {
            rt_handle,
            resolver,
            http: build_stream_http_client(),
            cmd_rx,
            internal_tx,
            internal_rx,
            snapshot_tx,
            event_tx,
            media_controls,
            queue: QueueState::default(),
            snapshot: PlaybackSnapshot::default(),
            generation: 0,
            start_paused: false,
            load_task: None,
            load_cancel: None,
            prefetch_task: None,
            prefetched_video_id: None,
            reusable_output: None,
            active_session: None,
            finished_notify: Arc::new(Notify::new()),
        }
    }

    pub(crate) async fn run(mut self) {
        info!("audio engine actor started");
        loop {
            let is_playing = matches!(self.snapshot.status, PlaybackStatus::Playing);
            let has_session = self.active_session.is_some();

            tokio::select! {
                maybe_cmd = self.cmd_rx.recv() => {
                    match maybe_cmd {
                        Some(AudioCommand::Shutdown) | None => {
                            self.shutdown();
                            break;
                        }
                        Some(cmd) => self.handle_command(cmd),
                    }
                }
                maybe_internal = self.internal_rx.recv() => {
                    if let Some(msg) = maybe_internal {
                        self.handle_internal(msg);
                    }
                }
                _ = self.finished_notify.notified(), if has_session => {
                    self.handle_track_finished();
                }
                // ~4 Hz live position/buffer updates ONLY while Playing (0 Hz when Paused/Stopped!).
                _ = tokio::time::sleep(PLAYING_TICK_INTERVAL), if is_playing => {
                    self.sync_live_metrics_and_publish(false);
                }
            }
        }
        info!("audio engine actor stopped");
    }

    fn handle_command(&mut self, cmd: AudioCommand) {
        match cmd {
            AudioCommand::PlayTrack {
                track,
                queue,
                index,
            } => {
                let selected = self.queue.play_track(track, queue, index);
                self.start_loading_track(selected, false);
            }
            AudioCommand::PlayQueueIndex(idx) => {
                if let Some(track) = self.queue.play_queue_index(idx) {
                    self.start_loading_track(track, false);
                }
            }
            AudioCommand::Enqueue(track) => {
                self.queue.enqueue(track);
                self.sync_queue_into_snapshot();
                self.publish_snapshot(false);
                self.schedule_next_track_prefetch();
            }
            AudioCommand::PlayNext(track) => {
                self.queue.play_next(track);
                self.sync_queue_into_snapshot();
                self.publish_snapshot(false);
                self.schedule_next_track_prefetch();
            }
            AudioCommand::TogglePlayPause => match self.snapshot.status {
                PlaybackStatus::Playing | PlaybackStatus::Buffering => self.pause_playback(),
                PlaybackStatus::Paused => self.resume_or_start_playback(),
                PlaybackStatus::Stopped | PlaybackStatus::Error(_) => {
                    self.resume_or_start_playback()
                }
            },
            AudioCommand::Play => self.resume_or_start_playback(),
            AudioCommand::Pause => self.pause_playback(),
            AudioCommand::Stop => self.stop_playback(false),
            AudioCommand::Next => {
                if let Some(track) = self.queue.next_track(false) {
                    self.start_loading_track(track, false);
                } else {
                    self.stop_playback(false);
                }
            }
            AudioCommand::Prev => {
                let pos_ms = self.current_position_ms();
                match self.queue.prev_action(pos_ms) {
                    PrevAction::RestartCurrent => {
                        if self.active_session.is_some() {
                            self.seek_to(0);
                        } else if let Some(track) = self.queue.current_track().cloned() {
                            self.start_loading_track(track, false);
                        }
                    }
                    PrevAction::SwitchTrack(track) => {
                        self.start_loading_track(track, false);
                    }
                    PrevAction::None => {}
                }
            }
            AudioCommand::SeekMs(ms) => {
                self.seek_to(ms);
            }
            AudioCommand::SetVolume(vol) => {
                let clamped = vol.clamp(0.0, 1.0);
                self.snapshot.volume = clamped;
                if clamped > 0.0 && self.snapshot.muted {
                    self.snapshot.muted = false;
                }
                if let Some(ref session) = self.active_session {
                    session.set_volume(clamped);
                    session.set_muted(self.snapshot.muted);
                }
                self.publish_snapshot(false);
            }
            AudioCommand::ToggleMute => {
                self.snapshot.muted = !self.snapshot.muted;
                if let Some(ref session) = self.active_session {
                    session.set_muted(self.snapshot.muted);
                }
                self.publish_snapshot(false);
            }
            AudioCommand::ToggleShuffle => {
                self.snapshot.shuffle = self.queue.toggle_shuffle();
                self.publish_snapshot(false);
                self.schedule_next_track_prefetch();
            }
            AudioCommand::CycleRepeat => {
                self.snapshot.repeat = self.queue.cycle_repeat();
                self.publish_snapshot(false);
                self.schedule_next_track_prefetch();
            }
            AudioCommand::ClearQueue => {
                self.queue.clear();
                self.stop_playback(true);
            }
            AudioCommand::UpdateCurrentTrackMeta(updated) => {
                self.queue.update_track_meta(&updated);
                let mut track_updated = false;
                if let Some(ref mut current) = self.snapshot.current_track {
                    if current.video_id == updated.video_id {
                        *current = updated.clone();
                        if self.snapshot.duration_ms == 0 {
                            if let Some(secs) = updated.duration_secs {
                                self.snapshot.duration_ms = secs.saturating_mul(1000);
                            }
                        }
                        track_updated = true;
                    }
                }
                self.sync_queue_into_snapshot();
                self.publish_snapshot(false);
                if track_updated {
                    let _ = self
                        .event_tx
                        .send(AudioEvent::TrackChanged(self.snapshot.current_track.clone()));
                }
            }
            AudioCommand::Shutdown => {
                self.shutdown();
            }
        }
    }

    fn handle_internal(&mut self, msg: InternalMsg) {
        match msg {
            InternalMsg::TrackReady {
                generation,
                video_id,
                decoder,
                primed_pcm,
                primed_eof,
                stream_info,
                buffered_bytes,
                stream_cancelled,
                started_at,
                resolve_ms,
                decoder_open_ms,
                prime_ms,
            } => {
                if generation != self.generation {
                    stream_cancelled.store(true, Ordering::Release);
                    return;
                }

                let sample_rate = decoder.sample_rate();
                let duration_ms = decoder
                    .duration_ms()
                    .or(stream_info.duration_ms)
                    .or_else(|| {
                        self.snapshot
                            .current_track
                            .as_ref()
                            .and_then(|t| t.duration_secs.map(|s| s.saturating_mul(1000)))
                    })
                    .unwrap_or(0);

                let ring_capacity = ring_buffer_capacity_samples(sample_rate);
                let (mut producer, consumer) = RingBuffer::<f32>::new(ring_capacity);

                let finished_notify = Arc::new(Notify::new());
                self.finished_notify = Arc::clone(&finished_notify);

                let clock = Arc::new(PlaybackClock::new(
                    sample_rate,
                    self.snapshot.volume,
                    self.snapshot.muted,
                    self.start_paused,
                    finished_notify,
                ));

                // Pre-fill ring buffer with the already-decoded initial PCM frames so the very
                // first OS audio callback outputs real audio immediately with zero underrun delay.
                let mut primed_written = 0usize;
                let max_even = (producer.slots() & !1).min(primed_pcm.len() & !1);
                if max_even >= 2 {
                    if let Ok(mut chunk) = producer.write_chunk(max_even) {
                        let (s1, s2) = chunk.as_mut_slices();
                        let n1 = s1.len();
                        s1.copy_from_slice(&primed_pcm[..n1]);
                        if !s2.is_empty() {
                            s2.copy_from_slice(&primed_pcm[n1..n1 + s2.len()]);
                        }
                        chunk.commit_all();
                        primed_written = max_even;
                    }
                }
                let leftover_primed = if primed_written < primed_pcm.len() {
                    primed_pcm[primed_written..].to_vec()
                } else {
                    Vec::new()
                };
                if primed_eof && leftover_primed.is_empty() {
                    clock.decoder_eof.store(true, Ordering::Release);
                }

                let output_t0 = Instant::now();
                let mut reused_output = false;
                let mut consumer_opt = Some(consumer);
                let mut output_opt: Option<AudioOutput> = None;

                if let Some(mut cached_out) = self.reusable_output.take() {
                    let c = consumer_opt.take().expect("consumer available");
                    if cached_out.try_reuse(sample_rate, c, Arc::clone(&clock)) {
                        reused_output = true;
                        output_opt = Some(cached_out);
                    } else {
                        // Sample rate changed or backend closed: drop old output off-thread and open fresh.
                        self.rt_handle.spawn_blocking(move || {
                            cached_out.stop();
                        });
                    }
                }

                let output = match output_opt {
                    Some(out) => out,
                    None => {
                        // If try_reuse failed, it consumed `consumer`; recreate the ring buffer & re-prime.
                        let fresh_consumer = match consumer_opt.take() {
                            Some(c) => c,
                            None => {
                                let (mut new_prod, new_cons) = RingBuffer::<f32>::new(ring_capacity);
                                if primed_written >= 2 {
                                    if let Ok(mut chunk) = new_prod.write_chunk(primed_written) {
                                        let (s1, s2) = chunk.as_mut_slices();
                                        let n1 = s1.len();
                                        s1.copy_from_slice(&primed_pcm[..n1]);
                                        if !s2.is_empty() {
                                            s2.copy_from_slice(&primed_pcm[n1..n1 + s2.len()]);
                                        }
                                        chunk.commit_all();
                                    }
                                }
                                producer = new_prod;
                                new_cons
                            }
                        };
                        match AudioOutput::start(sample_rate, fresh_consumer, Arc::clone(&clock)) {
                            Ok(out) => out,
                            Err(err) => {
                                stream_cancelled.store(true, Ordering::Release);
                                clock.request_stop();
                                self.set_error(err.to_string());
                                return;
                            }
                        }
                    }
                };
                let output_ms = output_t0.elapsed().as_millis() as u64;

                let pending_seek_ms = Arc::new(AtomicU64::new(NO_PENDING_SEEK));
                let decoder_clock = Arc::clone(&clock);
                let decoder_seek = Arc::clone(&pending_seek_ms);
                let decoder_cancel = Arc::clone(&stream_cancelled);
                let internal_tx = self.internal_tx.clone();

                let primed_state = PrimedAudio {
                    leftover_pcm: leftover_primed,
                    reached_eof: primed_eof,
                };
                let decoder_thread = match thread::Builder::new()
                    .name("ytm-audio-decoder".to_string())
                    .spawn(move || {
                        run_decoder_loop(
                            *decoder,
                            producer,
                            primed_state,
                            decoder_clock,
                            decoder_seek,
                            decoder_cancel,
                            internal_tx,
                            generation,
                        );
                    }) {
                    Ok(handle) => handle,
                    Err(err) => {
                        stream_cancelled.store(true, Ordering::Release);
                        output.stop();
                        self.set_error(format!("failed to spawn decoder thread: {err}"));
                        return;
                    }
                };

                self.active_session = Some(ActiveSession {
                    generation,
                    clock,
                    buffered_bytes: Arc::clone(&buffered_bytes),
                    stream_cancelled,
                    pending_seek_ms,
                    output: Some(output),
                    decoder_thread: Some(decoder_thread),
                });

                self.snapshot.duration_ms = duration_ms;
                self.snapshot.position_ms = 0;
                self.snapshot.buffered_bytes = buffered_bytes.load(Ordering::Relaxed);
                self.snapshot.status = if self.start_paused {
                    PlaybackStatus::Paused
                } else {
                    PlaybackStatus::Playing
                };

                info!(
                    video_id = %video_id,
                    client = %stream_info.client_name,
                    itag = stream_info.itag,
                    sample_rate,
                    resolve_ms,
                    decoder_open_ms,
                    prime_ms,
                    output_ms,
                    reused_output,
                    total_startup_ms = started_at.elapsed().as_millis() as u64,
                    "audio playback ready"
                );

                let status = self.snapshot.status.clone();
                self.publish_snapshot(true);
                let _ = self.event_tx.send(AudioEvent::StatusChanged(status));

                // Quietly pre-resolve the next track's stream URL in the background now that
                // current playback is live.
                self.schedule_next_track_prefetch();
            }
            InternalMsg::TrackLoadFailed { generation, error } => {
                if generation != self.generation {
                    return;
                }
                self.release_reusable_output();
                self.set_error(error);
            }
            InternalMsg::SeekCompleted {
                generation,
                actual_ms,
            } => {
                if generation != self.generation {
                    return;
                }
                self.snapshot.position_ms = actual_ms;
                self.publish_snapshot(true);
            }
            InternalMsg::DecodeFailed { generation, error } => {
                if generation != self.generation {
                    return;
                }
                self.cancel_active_pipeline(false);
                self.set_error(error);
            }
        }
    }

    fn handle_track_finished(&mut self) {
        let Some(ref session) = self.active_session else {
            return;
        };
        if session.generation != self.generation
            || !session.clock.output_finished.load(Ordering::Acquire)
        {
            return;
        }

        debug!(generation = self.generation, "track reached natural EOF");
        if let Some(next_track) = self.queue.next_track(true) {
            self.start_loading_track(next_track, false);
        } else {
            self.stop_playback(false);
        }
    }

    fn start_loading_track(&mut self, track: Track, start_paused: bool) {
        let started_at = Instant::now();
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.start_paused = start_paused;
        self.cancel_active_pipeline(true);

        // If the track we're about to play was NOT the currently prefetched target, drop stale prefetch.
        if self.prefetched_video_id.as_deref() != Some(track.video_id.as_str()) {
            self.cancel_prefetch();
        } else {
            // Keep any still-in-flight prefetch alive so `resolve_stream` deduplicates against it!
            self.prefetched_video_id = None;
            self.prefetch_task = None;
        }

        let estimated_duration_ms = track
            .duration_secs
            .map(|s| s.saturating_mul(1000))
            .unwrap_or(0);

        self.snapshot.current_track = Some(track.clone());
        self.snapshot.status = PlaybackStatus::Buffering;
        self.snapshot.position_ms = 0;
        self.snapshot.duration_ms = estimated_duration_ms;
        self.snapshot.buffered_bytes = 0;
        self.sync_queue_into_snapshot();

        self.publish_snapshot(true);
        let _ = self
            .event_tx
            .send(AudioEvent::TrackChanged(Some(track.clone())));
        let _ = self
            .event_tx
            .send(AudioEvent::StatusChanged(PlaybackStatus::Buffering));

        let stream_cancelled = Arc::new(AtomicBool::new(false));
        self.load_cancel = Some(Arc::clone(&stream_cancelled));

        let resolver = Arc::clone(&self.resolver);
        let http = self.http.clone();
        let rt_handle = self.rt_handle.clone();
        let internal_tx = self.internal_tx.clone();
        let video_id = track.video_id.clone();

        let task = self.rt_handle.spawn(async move {
            let resolve_t0 = Instant::now();
            let stream_info = match resolver.resolve_stream(&video_id, false).await {
                Ok(info) => info,
                Err(err) => {
                    if !stream_cancelled.load(Ordering::Acquire) {
                        let _ = internal_tx.send(InternalMsg::TrackLoadFailed {
                            generation,
                            error: err.to_string(),
                        });
                    }
                    return;
                }
            };
            let resolve_ms = resolve_t0.elapsed().as_millis() as u64;

            if stream_cancelled.load(Ordering::Acquire) {
                return;
            }

            let buffered_bytes = Arc::new(AtomicUsize::new(0));
            let source = ChunkedHttpSource::new(
                rt_handle.clone(),
                http,
                resolver,
                video_id.clone(),
                stream_info.clone(),
                Arc::clone(&buffered_bytes),
                Arc::clone(&stream_cancelled),
            );
            let mime = (!stream_info.mime_type.is_empty()).then(|| stream_info.mime_type.clone());
            let cancel_for_open = Arc::clone(&stream_cancelled);

            let probe_result = tokio::task::spawn_blocking(move || {
                let open_t0 = Instant::now();
                let mut decoder = AudioDecoder::open(Box::new(source), mime.as_deref())?;
                let decoder_open_ms = open_t0.elapsed().as_millis() as u64;

                // Prime ~40-60ms of decoded stereo PCM (2 packets) before attaching audio output
                // so the very first hardware callback plays real audio without an initial underrun.
                let prime_t0 = Instant::now();
                let target_samples = ((decoder.sample_rate().max(8_000) as usize * 50) / 1000) * 2;
                let mut primed_pcm = Vec::with_capacity(target_samples.max(4096));
                let mut pkt_buf = Vec::with_capacity(4096);
                let mut primed_eof = false;
                for _ in 0..3 {
                    if cancel_for_open.load(Ordering::Acquire) {
                        break;
                    }
                    match decoder.decode_next_stereo(&mut pkt_buf) {
                        Ok(true) => {
                            primed_pcm.extend_from_slice(&pkt_buf);
                            if primed_pcm.len() >= target_samples {
                                break;
                            }
                        }
                        Ok(false) => {
                            primed_eof = true;
                            break;
                        }
                        Err(err) => {
                            warn!(error = %err, "initial PCM prime packet failed; continuing");
                            break;
                        }
                    }
                }
                let prime_ms = prime_t0.elapsed().as_millis() as u64;
                Ok::<_, ytm_core::YtmError>((
                    decoder,
                    primed_pcm,
                    primed_eof,
                    decoder_open_ms,
                    prime_ms,
                ))
            })
            .await;

            if stream_cancelled.load(Ordering::Acquire) {
                return;
            }

            match probe_result {
                Ok(Ok((decoder, primed_pcm, primed_eof, decoder_open_ms, prime_ms))) => {
                    let _ = internal_tx.send(InternalMsg::TrackReady {
                        generation,
                        video_id,
                        decoder: Box::new(decoder),
                        primed_pcm,
                        primed_eof,
                        stream_info: Box::new(stream_info),
                        buffered_bytes,
                        stream_cancelled,
                        started_at,
                        resolve_ms,
                        decoder_open_ms,
                        prime_ms,
                    });
                }
                Ok(Err(err)) => {
                    let _ = internal_tx.send(InternalMsg::TrackLoadFailed {
                        generation,
                        error: err.to_string(),
                    });
                }
                Err(join_err) => {
                    let _ = internal_tx.send(InternalMsg::TrackLoadFailed {
                        generation,
                        error: format!("decoder probe task failed: {join_err}"),
                    });
                }
            }
        });

        self.load_task = Some(task);
    }

    fn pause_playback(&mut self) {
        if let Some(ref session) = self.active_session {
            session.pause();
            self.snapshot.position_ms = session.clock.position_ms();
            self.snapshot.buffered_bytes = session.buffered_bytes.load(Ordering::Relaxed);
            self.snapshot.status = PlaybackStatus::Paused;
            self.publish_snapshot(true);
            let _ = self
                .event_tx
                .send(AudioEvent::StatusChanged(PlaybackStatus::Paused));
        } else if matches!(self.snapshot.status, PlaybackStatus::Buffering) {
            self.start_paused = true;
            self.snapshot.status = PlaybackStatus::Paused;
            self.publish_snapshot(true);
            let _ = self
                .event_tx
                .send(AudioEvent::StatusChanged(PlaybackStatus::Paused));
        }
    }

    fn resume_or_start_playback(&mut self) {
        if let Some(ref session) = self.active_session {
            session.resume();
            self.snapshot.status = PlaybackStatus::Playing;
            self.publish_snapshot(true);
            let _ = self
                .event_tx
                .send(AudioEvent::StatusChanged(PlaybackStatus::Playing));
            return;
        }

        if self.load_task.is_some() && self.start_paused {
            self.start_paused = false;
            self.snapshot.status = PlaybackStatus::Buffering;
            self.publish_snapshot(true);
            let _ = self
                .event_tx
                .send(AudioEvent::StatusChanged(PlaybackStatus::Buffering));
            return;
        }

        if let Some(track) = self
            .queue
            .current_track()
            .cloned()
            .or_else(|| self.snapshot.current_track.clone())
        {
            self.start_loading_track(track, false);
        } else if let Some(track) = self.queue.play_queue_index(0) {
            self.start_loading_track(track, false);
        }
    }

    fn stop_playback(&mut self, clear_current_track: bool) {
        self.generation = self.generation.wrapping_add(1);
        self.start_paused = false;
        self.cancel_prefetch();
        self.cancel_active_pipeline(false);

        let track_changed = clear_current_track && self.snapshot.current_track.is_some();
        if clear_current_track {
            self.snapshot.current_track = None;
            self.snapshot.duration_ms = 0;
        }
        self.snapshot.status = PlaybackStatus::Stopped;
        self.snapshot.position_ms = 0;
        self.snapshot.buffered_bytes = 0;
        self.sync_queue_into_snapshot();

        self.publish_snapshot(true);
        if track_changed {
            let _ = self.event_tx.send(AudioEvent::TrackChanged(None));
        }
        let _ = self
            .event_tx
            .send(AudioEvent::StatusChanged(PlaybackStatus::Stopped));
    }

    fn seek_to(&mut self, target_ms: u64) {
        let clamped = if self.snapshot.duration_ms > 0 {
            target_ms.min(self.snapshot.duration_ms)
        } else {
            target_ms
        };
        if let Some(ref session) = self.active_session {
            session.seek(clamped);
            self.snapshot.position_ms = clamped;
            self.publish_snapshot(true);
        }
    }

    fn current_position_ms(&self) -> u64 {
        if let Some(ref session) = self.active_session {
            session.clock.position_ms()
        } else {
            self.snapshot.position_ms
        }
    }

    fn set_error(&mut self, msg: String) {
        warn!(error = %msg, "audio engine error");
        self.snapshot.status = PlaybackStatus::Error(msg.clone());
        self.publish_snapshot(true);
        let _ = self
            .event_tx
            .send(AudioEvent::StatusChanged(PlaybackStatus::Error(
                msg.clone(),
            )));
        let _ = self.event_tx.send(AudioEvent::Error(msg));
    }

    fn schedule_next_track_prefetch(&mut self) {
        // Only prefetch once the current track is actively loaded (never contend with active startup).
        if self.active_session.is_none() {
            return;
        }
        let Some(next) = self.queue.peek_next_track() else {
            return;
        };
        if self.prefetched_video_id.as_deref() == Some(next.video_id.as_str()) {
            return;
        }
        self.cancel_prefetch();
        let vid = next.video_id;
        self.prefetched_video_id = Some(vid.clone());
        let resolver = Arc::clone(&self.resolver);
        self.prefetch_task = Some(self.rt_handle.spawn(async move {
            let t0 = Instant::now();
            match resolver.resolve_stream(&vid, false).await {
                Ok(info) => debug!(
                    video_id = %vid,
                    client = %info.client_name,
                    itag = info.itag,
                    prefetch_ms = t0.elapsed().as_millis() as u64,
                    "prefetched next track stream URL"
                ),
                Err(err) => debug!(
                    video_id = %vid,
                    error = %err,
                    "background next-track stream prefetch skipped"
                ),
            }
        }));
    }

    fn cancel_prefetch(&mut self) {
        if let Some(task) = self.prefetch_task.take() {
            task.abort();
        }
        self.prefetched_video_id = None;
    }

    fn release_reusable_output(&mut self) {
        if let Some(output) = self.reusable_output.take() {
            self.rt_handle.spawn_blocking(move || {
                output.stop();
            });
        }
    }

    fn cancel_active_pipeline(&mut self, keep_output_for_switch: bool) {
        if let Some(cancel) = self.load_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        if let Some(task) = self.load_task.take() {
            task.abort();
        }
        if let Some(mut session) = self.active_session.take() {
            session.signal_stop_immediate();
            if keep_output_for_switch {
                if let Some(mut output) = session.output.take() {
                    output.detach();
                    if let Some(prev) = self.reusable_output.replace(output) {
                        self.rt_handle.spawn_blocking(move || {
                            prev.stop();
                        });
                    }
                }
            }
            // Join remaining decoder/output threads off the async runtime thread so switches stay instant.
            self.rt_handle.spawn_blocking(move || {
                session.stop_blocking();
            });
        }
        if !keep_output_for_switch {
            self.release_reusable_output();
        }
    }

    fn shutdown(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.cancel_prefetch();
        if let Some(cancel) = self.load_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        if let Some(task) = self.load_task.take() {
            task.abort();
        }
        if let Some(session) = self.active_session.take() {
            session.stop_blocking();
        }
        if let Some(output) = self.reusable_output.take() {
            output.stop();
        }
        self.snapshot.status = PlaybackStatus::Stopped;
        self.snapshot.position_ms = 0;
        self.snapshot.buffered_bytes = 0;
        let _ = self.snapshot_tx.send(self.snapshot.clone());
        self.media_controls.shutdown();
    }

    fn sync_queue_into_snapshot(&mut self) {
        self.snapshot.queue = self.queue.queue.clone();
        self.snapshot.queue_index = self.queue.current_index;
        self.snapshot.shuffle = self.queue.shuffle;
        self.snapshot.repeat = self.queue.repeat;
    }

    fn sync_live_metrics_and_publish(&mut self, force_media_pos: bool) {
        if let Some(ref session) = self.active_session {
            self.snapshot.position_ms = session.clock.position_ms();
            self.snapshot.buffered_bytes = session.buffered_bytes.load(Ordering::Relaxed);
        }
        self.publish_snapshot(force_media_pos);
    }

    fn publish_snapshot(&mut self, force_media_pos: bool) {
        let snap = self.snapshot.clone();
        self.snapshot_tx.send_replace(snap.clone());
        let _ = self.event_tx.send(AudioEvent::Snapshot(snap));
        self.media_controls.sync(&self.snapshot, force_media_pos);
    }
}

struct PrimedAudio {
    leftover_pcm: Vec<f32>,
    reached_eof: bool,
}

#[allow(clippy::too_many_arguments)]
fn run_decoder_loop(
    mut decoder: AudioDecoder,
    mut producer: rtrb::Producer<f32>,
    primed: PrimedAudio,
    clock: Arc<PlaybackClock>,
    pending_seek_ms: Arc<AtomicU64>,
    stream_cancelled: Arc<AtomicBool>,
    internal_tx: mpsc::UnboundedSender<InternalMsg>,
    generation: u64,
) {
    let initial_pcm = primed.leftover_pcm;
    let mut reached_eof = primed.reached_eof;
    let mut pcm = Vec::with_capacity(4096);

    // Flush any leftover primed samples that didn't fit in the initial ring buffer fill.
    if !initial_pcm.is_empty() {
        let mut offset = 0usize;
        while offset < initial_pcm.len() {
            if clock.stopped.load(Ordering::Acquire) || stream_cancelled.load(Ordering::Acquire) {
                return;
            }
            if pending_seek_ms.load(Ordering::Acquire) != NO_PENDING_SEEK {
                break;
            }
            let free = producer.slots() & !1;
            if free >= 2 {
                let to_write = (initial_pcm.len() - offset).min(free);
                if let Ok(mut chunk) = producer.write_chunk(to_write) {
                    let (s1, s2) = chunk.as_mut_slices();
                    let n1 = s1.len();
                    s1.copy_from_slice(&initial_pcm[offset..offset + n1]);
                    if !s2.is_empty() {
                        s2.copy_from_slice(&initial_pcm[offset + n1..offset + n1 + s2.len()]);
                    }
                    chunk.commit_all();
                    offset += to_write;
                    clock.notify_output();
                }
            } else {
                let guard = clock
                    .decoder_wake_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if !clock.stopped.load(Ordering::Acquire)
                    && pending_seek_ms.load(Ordering::Acquire) == NO_PENDING_SEEK
                    && producer.slots() < 2
                {
                    let _ = clock
                        .decoder_wake_cv
                        .wait_timeout(guard, Duration::from_millis(15));
                }
            }
        }
    }

    loop {
        if clock.stopped.load(Ordering::Acquire) || stream_cancelled.load(Ordering::Acquire) {
            break;
        }

        let seek_target = pending_seek_ms.swap(NO_PENDING_SEEK, Ordering::AcqRel);
        if seek_target != NO_PENDING_SEEK {
            match decoder.seek_ms(seek_target) {
                Ok(actual_ms) => {
                    reached_eof = false;
                    clock.decoder_eof.store(false, Ordering::Release);
                    clock.set_seek_position(actual_ms);
                    clock.request_flush();
                    let _ = internal_tx.send(InternalMsg::SeekCompleted {
                        generation,
                        actual_ms,
                    });

                    // When playing, wait briefly for output to drain stale pre-seek samples.
                    if !clock.paused.load(Ordering::Acquire) {
                        let start = Instant::now();
                        while clock.flush_pending.load(Ordering::Acquire)
                            && !clock.stopped.load(Ordering::Acquire)
                            && !clock.paused.load(Ordering::Acquire)
                            && start.elapsed() < Duration::from_millis(50)
                        {
                            let guard = clock
                                .decoder_wake_lock
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            let _ = clock
                                .decoder_wake_cv
                                .wait_timeout(guard, Duration::from_millis(5));
                        }
                    }
                }
                Err(err) => {
                    warn!(target_ms = seek_target, error = %err, "decoder seek failed");
                }
            }
            continue;
        }

        // Park completely while paused if post-seek flush is deferred or ring buffer is full.
        if clock.paused.load(Ordering::Acquire)
            && (clock.flush_pending.load(Ordering::Acquire) || producer.slots() < 2)
        {
            let guard = clock
                .decoder_wake_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if clock.paused.load(Ordering::Acquire)
                && !clock.stopped.load(Ordering::Acquire)
                && pending_seek_ms.load(Ordering::Acquire) == NO_PENDING_SEEK
                && (clock.flush_pending.load(Ordering::Acquire) || producer.slots() < 2)
            {
                drop(clock.decoder_wake_cv.wait(guard));
            }
            continue;
        }

        let decode_step = if reached_eof {
            Ok(false)
        } else {
            decoder.decode_next_stereo(&mut pcm)
        };

        match decode_step {
            Ok(true) => {
                let mut offset = 0usize;
                while offset < pcm.len() {
                    if clock.stopped.load(Ordering::Acquire)
                        || stream_cancelled.load(Ordering::Acquire)
                    {
                        return;
                    }
                    if pending_seek_ms.load(Ordering::Acquire) != NO_PENDING_SEEK {
                        break;
                    }
                    if clock.paused.load(Ordering::Acquire)
                        && clock.flush_pending.load(Ordering::Acquire)
                    {
                        break;
                    }

                    let free = producer.slots() & !1;
                    if free >= 2 {
                        let to_write = (pcm.len() - offset).min(free);
                        if let Ok(mut chunk) = producer.write_chunk(to_write) {
                            let (s1, s2) = chunk.as_mut_slices();
                            let n1 = s1.len();
                            s1.copy_from_slice(&pcm[offset..offset + n1]);
                            if !s2.is_empty() {
                                s2.copy_from_slice(&pcm[offset + n1..offset + n1 + s2.len()]);
                            }
                            chunk.commit_all();
                            offset += to_write;
                            clock.notify_output();
                        }
                    } else {
                        let guard = clock
                            .decoder_wake_lock
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if !clock.stopped.load(Ordering::Acquire)
                            && pending_seek_ms.load(Ordering::Acquire) == NO_PENDING_SEEK
                            && producer.slots() < 2
                        {
                            if clock.paused.load(Ordering::Acquire) {
                                drop(clock.decoder_wake_cv.wait(guard));
                            } else {
                                let _ = clock
                                    .decoder_wake_cv
                                    .wait_timeout(guard, Duration::from_millis(15));
                            }
                        }
                    }
                }
            }
            Ok(false) => {
                if !clock.stopped.load(Ordering::Acquire)
                    && !stream_cancelled.load(Ordering::Acquire)
                {
                    clock.decoder_eof.store(true, Ordering::Release);
                    clock.notify_output();
                }

                // Wait until output finishes draining or user seeks backwards.
                let guard = clock
                    .decoder_wake_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if !clock.stopped.load(Ordering::Acquire)
                    && !clock.output_finished.load(Ordering::Acquire)
                    && pending_seek_ms.load(Ordering::Acquire) == NO_PENDING_SEEK
                {
                    let _ = clock
                        .decoder_wake_cv
                        .wait_timeout(guard, Duration::from_millis(50));
                }
                if clock.output_finished.load(Ordering::Acquire) {
                    break;
                }
            }
            Err(err) => {
                if !clock.stopped.load(Ordering::Acquire)
                    && !stream_cancelled.load(Ordering::Acquire)
                {
                    let _ = internal_tx.send(InternalMsg::DecodeFailed {
                        generation,
                        error: err.to_string(),
                    });
                }
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::future::Future;
    use std::pin::Pin;
    use ytm_core::{LikeStatus, YtmError};

    fn make_track(id: &str) -> Track {
        Track {
            video_id: id.to_string(),
            title: format!("Title {id}"),
            artists: vec![format!("Artist {id}")],
            artist_refs: Vec::new(),
            album: Some("Test Album".to_string()),
            duration_secs: Some(180),
            thumbnail_url: None,
            like_status: LikeStatus::Indifferent,
            playlist_id: None,
            set_video_id: None,
        }
    }

    #[test]
    fn queue_linear_next_repeat_modes_and_prev_restart() {
        let mut q = QueueState::default();
        let tracks = vec![make_track("t0"), make_track("t1"), make_track("t2")];
        let playing = q.play_track(tracks[0].clone(), tracks.clone(), 0);
        assert_eq!(playing.video_id, "t0");
        assert_eq!(q.current_index, Some(0));

        // RepeatMode::Off: advance t0 -> t1 -> t2 -> None
        assert_eq!(q.next_track(true).unwrap().video_id, "t1");
        assert_eq!(q.next_track(true).unwrap().video_id, "t2");
        assert!(q.next_track(true).is_none());

        // Prev with position > 3s restarts current track instead of moving back
        assert_eq!(q.prev_action(3_001), PrevAction::RestartCurrent);
        assert_eq!(q.current_index, Some(2));

        // Prev with position <= 3s goes to previous track
        assert_eq!(
            q.prev_action(3_000),
            PrevAction::SwitchTrack(make_track("t1"))
        );
        assert_eq!(
            q.prev_action(500),
            PrevAction::SwitchTrack(make_track("t0"))
        );
        // At index 0 with RepeatMode::Off, Prev restarts current
        assert_eq!(q.prev_action(0), PrevAction::RestartCurrent);

        // CycleRepeat: Off -> All -> One -> Off
        assert_eq!(q.cycle_repeat(), RepeatMode::All);
        // At index 0 with RepeatMode::All, Prev wraps to last track (t2)
        assert_eq!(q.prev_action(0), PrevAction::SwitchTrack(make_track("t2")));
        // At last track with RepeatMode::All, Next wraps to index 0 (t0)
        assert_eq!(q.next_track(true).unwrap().video_id, "t0");

        // RepeatMode::One repeats current track on natural EOF, advances on manual Next
        assert_eq!(q.cycle_repeat(), RepeatMode::One);
        assert_eq!(q.next_track(true).unwrap().video_id, "t0");
        assert_eq!(q.next_track(false).unwrap().video_id, "t1");
        assert_eq!(q.cycle_repeat(), RepeatMode::Off);
    }

    #[test]
    fn queue_shuffle_visits_all_tracks_and_honors_play_next() {
        let mut q = QueueState::default();
        let tracks: Vec<Track> = (0..6).map(|i| make_track(&format!("s{i}"))).collect();
        q.play_track(tracks[2].clone(), tracks, 2);

        assert!(q.toggle_shuffle());
        assert_eq!(q.current_index, Some(2));

        // PlayNext inserts immediately after current track even in shuffle mode!
        q.play_next(make_track("inserted_next"));
        let next_up = q.next_track(false).expect("play_next track should be immediate next");
        assert_eq!(next_up.video_id, "inserted_next");

        // Remaining tracks visit every other item in queue without duplicates.
        let mut visited = HashSet::new();
        visited.insert("s2".to_string());
        visited.insert("inserted_next".to_string());
        while let Some(t) = q.next_track(true) {
            assert!(
                visited.insert(t.video_id.clone()),
                "duplicate track {} visited before shuffle pass completed",
                t.video_id
            );
        }
        assert_eq!(visited.len(), 7);
    }

    #[test]
    fn queue_enqueue_play_index_meta_update_and_clear() {
        let mut q = QueueState::default();
        q.enqueue(make_track("a"));
        q.enqueue(make_track("b"));
        assert_eq!(q.queue.len(), 2);

        let chosen = q.play_queue_index(1).expect("play index 1");
        assert_eq!(chosen.video_id, "b");
        assert!(q.play_queue_index(99).is_none());

        let mut liked_b = make_track("b");
        liked_b.like_status = LikeStatus::Liked;
        q.update_track_meta(&liked_b);
        assert_eq!(q.current_track().unwrap().like_status, LikeStatus::Liked);

        q.clear();
        assert!(q.queue.is_empty());
        assert_eq!(q.current_index, None);
    }

    #[test]
    fn queue_peek_next_track_honors_linear_shuffle_and_repeat_without_mutating() {
        let mut q = QueueState::default();
        let tracks = vec![make_track("t0"), make_track("t1"), make_track("t2")];
        q.play_track(tracks[0].clone(), tracks.clone(), 0);

        // Linear: peeks t1 without advancing current_index.
        assert_eq!(q.peek_next_track().unwrap().video_id, "t1");
        assert_eq!(q.current_index, Some(0));

        // At last track with RepeatMode::Off: no next track to prefetch.
        q.play_queue_index(2);
        assert!(q.peek_next_track().is_none());

        // With RepeatMode::All: wraps around and peeks t0.
        q.repeat = RepeatMode::All;
        assert_eq!(q.peek_next_track().unwrap().video_id, "t0");
        assert_eq!(q.current_index, Some(2));

        // PlayNext inserts immediately after current and updates peek_next_track cleanly.
        q.repeat = RepeatMode::Off;
        q.play_queue_index(0);
        q.play_next(make_track("urgent_next"));
        assert_eq!(q.peek_next_track().unwrap().video_id, "urgent_next");

        // Shuffle mode: peek matches the exact track next_track(false) will pick.
        q.toggle_shuffle();
        let peeked = q.peek_next_track().map(|t| t.video_id);
        let actual = q.next_track(false).map(|t| t.video_id);
        assert_eq!(peeked, actual);
    }

    struct DummyResolver;
    impl StreamResolver for DummyResolver {
        fn resolve_stream<'a>(
            &'a self,
            _video_id: &'a str,
            _force_refresh: bool,
        ) -> Pin<Box<dyn Future<Output = Result<AudioStreamInfo, YtmError>> + Send + 'a>> {
            Box::pin(async { Err(YtmError::StreamUnavailable("dummy".to_string())) })
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn engine_actor_handles_control_commands_and_shuts_down_cleanly() {
        let (handle, mut snap_rx, mut event_rx) =
            crate::AudioEngineHandle::spawn(Handle::current(), Arc::new(DummyResolver), None)
                .expect("spawn engine");

        handle.send(AudioCommand::SetVolume(0.6));
        handle.send(AudioCommand::ToggleMute);
        handle.send(AudioCommand::ToggleShuffle);
        handle.send(AudioCommand::CycleRepeat);
        handle.send(AudioCommand::Enqueue(make_track("q1")));

        // Wait until the final Enqueue update is reflected in the watch snapshot.
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                snap_rx.changed().await.expect("watch open");
                let snap = snap_rx.borrow().clone();
                if snap.queue.len() == 1 {
                    assert!((snap.volume - 0.6).abs() < 1e-6);
                    assert!(snap.muted);
                    assert!(snap.shuffle);
                    assert_eq!(snap.repeat, RepeatMode::All);
                    assert_eq!(snap.status, PlaybackStatus::Stopped);
                    break;
                }
            }
        })
        .await
        .expect("timed out waiting for engine snapshot");

        // Broadcast channel received discrete snapshot events.
        assert!(event_rx.try_recv().is_ok());

        handle.send(AudioCommand::ClearQueue);
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                snap_rx.changed().await.expect("watch open");
                if snap_rx.borrow().queue.is_empty() {
                    break;
                }
            }
        })
        .await
        .expect("timed out waiting for ClearQueue");

        handle.send(AudioCommand::Shutdown);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn engine_actor_unmutes_when_setting_positive_volume() {
        let (handle, mut snap_rx, _event_rx) =
            crate::AudioEngineHandle::spawn(Handle::current(), Arc::new(DummyResolver), None)
                .expect("spawn engine");

        // Mute first, then set volume to 0.0 (remains muted), then raise to 0.45 (must unmute).
        handle.send(AudioCommand::ToggleMute);
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                snap_rx.changed().await.expect("watch open");
                if snap_rx.borrow().muted {
                    break;
                }
            }
        })
        .await
        .expect("timed out waiting for mute");

        handle.send(AudioCommand::SetVolume(0.0));
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                snap_rx.changed().await.expect("watch open");
                let snap = snap_rx.borrow().clone();
                if snap.volume == 0.0 {
                    assert!(snap.muted, "SetVolume(0.0) while muted should stay muted");
                    break;
                }
            }
        })
        .await
        .expect("timed out waiting for SetVolume(0.0)");

        handle.send(AudioCommand::SetVolume(0.45));
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                snap_rx.changed().await.expect("watch open");
                let snap = snap_rx.borrow().clone();
                if (snap.volume - 0.45).abs() < 1e-6 {
                    assert!(
                        !snap.muted,
                        "SetVolume(> 0.0) while muted must clear muted flag"
                    );
                    break;
                }
            }
        })
        .await
        .expect("timed out waiting for SetVolume(0.45) unmute");

        handle.send(AudioCommand::Shutdown);
    }
}

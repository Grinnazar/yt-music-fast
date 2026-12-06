use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use tracing::{info, warn};
use ytm_core::YtmError;

use super::{drain_ring_consumer, GainSmoother, LinearResampler, PlaybackClock};

enum WinCmd {
    Play,
    Pause,
    Attach { start_paused: bool },
    Detach,
    Stop,
}

enum WinPendingSwap {
    Attach {
        track_sample_rate: u32,
        consumer: rtrb::Consumer<f32>,
        clock: Arc<PlaybackClock>,
    },
    Detach,
}

trait OutputSample: cpal::SizedSample {
    fn from_f32_clamped(sample: f32) -> Self;
}

impl OutputSample for f32 {
    #[inline]
    fn from_f32_clamped(sample: f32) -> Self {
        sample.clamp(-1.0, 1.0)
    }
}

impl OutputSample for i16 {
    #[inline]
    fn from_f32_clamped(sample: f32) -> Self {
        let clamped = sample.clamp(-1.0, 1.0);
        (clamped * i16::MAX as f32) as i16
    }
}

impl OutputSample for u16 {
    #[inline]
    fn from_f32_clamped(sample: f32) -> Self {
        let clamped = sample.clamp(-1.0, 1.0);
        ((clamped * 0.5 + 0.5) * u16::MAX as f32) as u16
    }
}

pub struct WindowsOutput {
    cmd_tx: mpsc::Sender<WinCmd>,
    shared: Arc<PlaybackClock>,
    pending_swap: Arc<Mutex<Option<WinPendingSwap>>>,
    alive: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl WindowsOutput {
    pub fn start(
        track_sample_rate: u32,
        consumer: rtrb::Consumer<f32>,
        shared: Arc<PlaybackClock>,
    ) -> Result<Self, YtmError> {
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), YtmError>>(1);
        let (cmd_tx, cmd_rx) = mpsc::channel::<WinCmd>();
        let thread_shared = Arc::clone(&shared);
        let pending_swap = Arc::new(Mutex::new(None));
        let alive = Arc::new(AtomicBool::new(true));
        let thread_swap = Arc::clone(&pending_swap);
        let thread_alive = Arc::clone(&alive);

        let thread = thread::Builder::new()
            .name("ytm-audio-wasapi".to_string())
            .spawn(move || {
                let stream = match create_wasapi_stream(
                    track_sample_rate,
                    consumer,
                    Arc::clone(&thread_shared),
                    thread_swap,
                    Arc::clone(&thread_alive),
                ) {
                    Ok(s) => s,
                    Err(err) => {
                        thread_alive.store(false, Ordering::Release);
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };

                if !thread_shared.paused.load(Ordering::Acquire) {
                    if let Err(err) = stream.play() {
                        thread_alive.store(false, Ordering::Release);
                        let _ = init_tx.send(Err(YtmError::Audio(format!(
                            "failed to start WASAPI stream: {err}"
                        ))));
                        return;
                    }
                } else {
                    let _ = stream.pause();
                }

                let _ = init_tx.send(Ok(()));

                // Blocks with ~0% CPU until Play / Pause / Attach / Detach / Stop commands arrive.
                while let Ok(cmd) = cmd_rx.recv() {
                    match cmd {
                        WinCmd::Play => {
                            if let Err(err) = stream.play() {
                                warn!(error = %err, "WASAPI stream.play() failed");
                            }
                        }
                        WinCmd::Pause | WinCmd::Detach => {
                            if let Err(err) = stream.pause() {
                                warn!(error = %err, "WASAPI stream.pause() failed");
                            }
                        }
                        WinCmd::Attach { start_paused } => {
                            if start_paused {
                                let _ = stream.pause();
                            } else if let Err(err) = stream.play() {
                                warn!(error = %err, "WASAPI stream.play() failed on reuse");
                            }
                        }
                        WinCmd::Stop => {
                            let _ = stream.pause();
                            break;
                        }
                    }
                }
                thread_alive.store(false, Ordering::Release);
                drop(stream);
            })
            .map_err(|e| YtmError::Audio(format!("failed to spawn WASAPI thread: {e}")))?;

        match init_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                cmd_tx,
                shared,
                pending_swap,
                alive,
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                Err(YtmError::Audio(
                    "WASAPI output thread exited during initialization".to_string(),
                ))
            }
        }
    }

    /// Reuses the already-open WASAPI output stream (even across 44.1 kHz <-> 48 kHz track rate
    /// changes thanks to the built-in `LinearResampler`), avoiding COM/WASAPI device reopen latency.
    pub fn try_reuse(
        &mut self,
        track_sample_rate: u32,
        consumer: rtrb::Consumer<f32>,
        shared: Arc<PlaybackClock>,
    ) -> bool {
        if !self.alive.load(Ordering::Acquire) {
            return false;
        }
        self.shared.request_stop();
        let start_paused = shared.paused.load(Ordering::Acquire);
        {
            let mut guard = self
                .pending_swap
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(WinPendingSwap::Attach {
                track_sample_rate,
                consumer,
                clock: Arc::clone(&shared),
            });
        }
        self.shared = shared;
        self.cmd_tx.send(WinCmd::Attach { start_paused }).is_ok()
    }

    /// Pauses and detaches the current track while keeping the WASAPI stream warm for track switch.
    pub fn detach(&mut self) {
        self.shared.request_stop();
        {
            let mut guard = self
                .pending_swap
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(WinPendingSwap::Detach);
        }
        let _ = self.cmd_tx.send(WinCmd::Detach);
    }

    pub fn pause(&self) {
        self.shared.set_paused(true);
        let _ = self.cmd_tx.send(WinCmd::Pause);
    }

    pub fn resume(&self) {
        self.shared.set_paused(false);
        let _ = self.cmd_tx.send(WinCmd::Play);
    }

    pub fn stop(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        self.shared.request_stop();
        {
            let mut guard = self
                .pending_swap
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(WinPendingSwap::Detach);
        }
        let _ = self.cmd_tx.send(WinCmd::Stop);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WindowsOutput {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

fn create_wasapi_stream(
    track_sample_rate: u32,
    consumer: rtrb::Consumer<f32>,
    shared: Arc<PlaybackClock>,
    pending_swap: Arc<Mutex<Option<WinPendingSwap>>>,
    alive: Arc<AtomicBool>,
) -> Result<Stream, YtmError> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| YtmError::Audio("no default Windows audio output device".to_string()))?;

    let default_cfg = device
        .default_output_config()
        .map_err(|e| YtmError::Audio(format!("failed to query WASAPI default config: {e}")))?;

    let sample_format = default_cfg.sample_format();
    let stream_cfg: StreamConfig = default_cfg.into();
    let device_rate = stream_cfg.sample_rate.0;
    let device_channels = stream_cfg.channels as usize;

    info!(
        track_sample_rate,
        device_rate,
        device_channels,
        ?sample_format,
        "opening Windows WASAPI output stream"
    );

    match sample_format {
        SampleFormat::F32 => build_typed_stream::<f32>(
            &device,
            &stream_cfg,
            track_sample_rate,
            device_rate,
            device_channels,
            consumer,
            shared,
            pending_swap,
            alive,
        ),
        SampleFormat::I16 => build_typed_stream::<i16>(
            &device,
            &stream_cfg,
            track_sample_rate,
            device_rate,
            device_channels,
            consumer,
            shared,
            pending_swap,
            alive,
        ),
        SampleFormat::U16 => build_typed_stream::<u16>(
            &device,
            &stream_cfg,
            track_sample_rate,
            device_rate,
            device_channels,
            consumer,
            shared,
            pending_swap,
            alive,
        ),
        other => Err(YtmError::Audio(format!(
            "unsupported WASAPI sample format: {other:?}"
        ))),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_typed_stream<T: OutputSample>(
    device: &cpal::Device,
    config: &StreamConfig,
    track_sample_rate: u32,
    device_rate: u32,
    device_channels: usize,
    consumer: rtrb::Consumer<f32>,
    shared: Arc<PlaybackClock>,
    pending_swap: Arc<Mutex<Option<WinPendingSwap>>>,
    alive: Arc<AtomicBool>,
) -> Result<Stream, YtmError> {
    let mut needs_resample = track_sample_rate != device_rate;
    let mut resampler = LinearResampler::new(track_sample_rate, device_rate);
    let mut smoother = GainSmoother::new(device_rate, shared.target_gain());
    let mut active_consumer: Option<rtrb::Consumer<f32>> = Some(consumer);
    let mut active_clock: Option<Arc<PlaybackClock>> = Some(shared);

    let err_fn = move |err| {
        warn!(error = %err, "WASAPI audio stream error; will reopen on next track");
        alive.store(false, Ordering::Release);
    };

    let stream = device
        .build_output_stream(
            config,
            move |output: &mut [T], _| {
                // Non-blocking swap check so real-time audio callbacks never contend.
                if let Ok(mut guard) = pending_swap.try_lock() {
                    if let Some(swap) = guard.take() {
                        match swap {
                            WinPendingSwap::Attach {
                                track_sample_rate: new_rate,
                                consumer: new_consumer,
                                clock: new_clock,
                            } => {
                                needs_resample = new_rate != device_rate;
                                resampler = LinearResampler::new(new_rate, device_rate);
                                smoother = GainSmoother::new(device_rate, new_clock.target_gain());
                                active_consumer = Some(new_consumer);
                                active_clock = Some(new_clock);
                            }
                            WinPendingSwap::Detach => {
                                active_consumer = None;
                                active_clock = None;
                            }
                        }
                    }
                }

                if let (Some(consumer), Some(clock)) =
                    (active_consumer.as_mut(), active_clock.as_ref())
                {
                    render_callback(
                        output,
                        device_channels,
                        needs_resample,
                        &mut resampler,
                        &mut smoother,
                        consumer,
                        clock,
                    );
                } else {
                    output.fill(T::from_f32_clamped(0.0));
                }
            },
            err_fn,
            None,
        )
        .map_err(|e| YtmError::Audio(format!("failed to build WASAPI output stream: {e}")))?;

    Ok(stream)
}

fn pop_stereo_frame(consumer: &mut rtrb::Consumer<f32>) -> Option<[f32; 2]> {
    if consumer.slots() < 2 {
        return None;
    }
    let l = consumer.pop().ok()?;
    let r = consumer.pop().ok()?;
    Some([l, r])
}

fn render_callback<T: OutputSample>(
    output: &mut [T],
    device_channels: usize,
    needs_resample: bool,
    resampler: &mut LinearResampler,
    smoother: &mut GainSmoother,
    consumer: &mut rtrb::Consumer<f32>,
    shared: &Arc<PlaybackClock>,
) {
    if shared.flush_pending.swap(false, Ordering::AcqRel) {
        drain_ring_consumer(consumer);
        resampler.reset();
        shared.try_notify_decoder();
    }

    if shared.stopped.load(Ordering::Acquire) || shared.paused.load(Ordering::Acquire) {
        let zero = T::from_f32_clamped(0.0);
        output.fill(zero);
        return;
    }

    let channels = device_channels.max(1);
    let target_gain = shared.target_gain();
    let mut consumed_src_frames = 0u64;
    let mut underran = false;

    for frame in output.chunks_exact_mut(channels) {
        let stereo = if needs_resample {
            match resampler.next_frame(|| pop_stereo_frame(consumer)) {
                Some((s, consumed)) => {
                    consumed_src_frames += consumed;
                    Some(s)
                }
                None => None,
            }
        } else {
            match pop_stereo_frame(consumer) {
                Some(s) => {
                    consumed_src_frames += 1;
                    Some(s)
                }
                None => None,
            }
        };

        let [l, r] = match stereo {
            Some([raw_l, raw_r]) => {
                let g = smoother.next_gain(target_gain);
                [raw_l * g, raw_r * g]
            }
            None => {
                underran = true;
                [0.0, 0.0]
            }
        };

        match channels {
            1 => {
                frame[0] = T::from_f32_clamped((l + r) * 0.5);
            }
            2 => {
                frame[0] = T::from_f32_clamped(l);
                frame[1] = T::from_f32_clamped(r);
            }
            _ => {
                frame[0] = T::from_f32_clamped(l);
                frame[1] = T::from_f32_clamped(r);
                let zero = T::from_f32_clamped(0.0);
                for ch in &mut frame[2..] {
                    *ch = zero;
                }
            }
        }
    }

    if consumed_src_frames > 0 {
        shared.advance_frames(consumed_src_frames);
        shared.try_notify_decoder();
    }

    if underran
        && shared.decoder_eof.load(Ordering::Acquire)
        && consumer.slots() < 2
        && !shared.output_finished.swap(true, Ordering::AcqRel)
    {
        shared.finished_notify.notify_one();
    }
}

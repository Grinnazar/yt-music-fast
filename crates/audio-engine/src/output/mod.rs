use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use tokio::sync::Notify;
use ytm_core::YtmError;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;

/// Perceptual volume curve (`volume^2`) with mute gating.
///
/// Maps linear UI slider `[0.0, 1.0]` to a natural perceptual amplitude scale,
/// returning `0.0` immediately when `muted` is true.
pub fn perceptual_gain(volume: f32, muted: bool) -> f32 {
    if muted {
        return 0.0;
    }
    let v = volume.clamp(0.0, 1.0);
    v * v
}

/// Click-free per-frame linear gain smoother (~10ms ramp time).
#[derive(Debug, Clone)]
pub struct GainSmoother {
    current: f32,
    step_per_frame: f32,
}

impl GainSmoother {
    pub fn new(sample_rate: u32, initial_gain: f32) -> Self {
        let ramp_frames = (sample_rate.max(8_000) as f32 * 0.01).max(1.0);
        Self {
            current: initial_gain,
            step_per_frame: 1.0 / ramp_frames,
        }
    }

    #[inline]
    pub fn next_gain(&mut self, target: f32) -> f32 {
        let diff = target - self.current;
        if diff.abs() <= self.step_per_frame {
            self.current = target;
        } else if diff > 0.0 {
            self.current += self.step_per_frame;
        } else {
            self.current -= self.step_per_frame;
        }
        self.current
    }
}

/// Stereo linear resampler for mismatched track vs device sample rates (e.g. 44.1 kHz -> 48 kHz).
#[derive(Debug, Clone)]
pub struct LinearResampler {
    ratio: f64,
    phase: f64,
    prev: [f32; 2],
    curr: [f32; 2],
    have_prev: bool,
    have_curr: bool,
}

impl LinearResampler {
    pub fn new(src_rate: u32, dst_rate: u32) -> Self {
        let src = src_rate.max(1) as f64;
        let dst = dst_rate.max(1) as f64;
        Self {
            ratio: src / dst,
            phase: 0.0,
            prev: [0.0, 0.0],
            curr: [0.0, 0.0],
            have_prev: false,
            have_curr: false,
        }
    }

    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.prev = [0.0, 0.0];
        self.curr = [0.0, 0.0];
        self.have_prev = false;
        self.have_curr = false;
    }

    /// Produces the next resampled stereo frame and returns `(stereo_frame, consumed_source_frames)`.
    ///
    /// Returns `None` if the input source does not currently have enough frames.
    pub fn next_frame<F>(&mut self, mut pop_src: F) -> Option<([f32; 2], u64)>
    where
        F: FnMut() -> Option<[f32; 2]>,
    {
        let mut consumed = 0u64;

        if !self.have_prev {
            self.prev = pop_src()?;
            self.have_prev = true;
            consumed += 1;
        }

        if !self.have_curr {
            self.curr = pop_src()?;
            self.have_curr = true;
            consumed += 1;
        }

        while self.phase >= 1.0 {
            let next = pop_src()?;
            self.prev = self.curr;
            self.curr = next;
            self.phase -= 1.0;
            consumed += 1;
        }

        let t = self.phase as f32;
        let out = [
            self.prev[0] + (self.curr[0] - self.prev[0]) * t,
            self.prev[1] + (self.curr[1] - self.prev[1]) * t,
        ];
        self.phase += self.ratio;
        Some((out, consumed))
    }
}

/// Shared lock-free playback synchronization state between decoder, audio output, and engine.
pub struct PlaybackClock {
    pub sample_rate: u32,
    pub volume_bits: AtomicU32,
    pub muted: AtomicBool,
    pub paused: AtomicBool,
    pub stopped: AtomicBool,
    pub decoder_eof: AtomicBool,
    pub output_finished: AtomicBool,
    pub flush_pending: AtomicBool,
    base_pos_ms: AtomicU64,
    played_frames: AtomicU64,
    position_ms: AtomicU64,
    pub wake_lock: Mutex<()>,
    pub wake_cv: Condvar,
    pub decoder_wake_lock: Mutex<()>,
    pub decoder_wake_cv: Condvar,
    pub finished_notify: Arc<Notify>,
}

impl PlaybackClock {
    pub fn new(
        sample_rate: u32,
        volume: f32,
        muted: bool,
        start_paused: bool,
        finished_notify: Arc<Notify>,
    ) -> Self {
        Self {
            sample_rate: sample_rate.max(1),
            volume_bits: AtomicU32::new(volume.clamp(0.0, 1.0).to_bits()),
            muted: AtomicBool::new(muted),
            paused: AtomicBool::new(start_paused),
            stopped: AtomicBool::new(false),
            decoder_eof: AtomicBool::new(false),
            output_finished: AtomicBool::new(false),
            flush_pending: AtomicBool::new(false),
            base_pos_ms: AtomicU64::new(0),
            played_frames: AtomicU64::new(0),
            position_ms: AtomicU64::new(0),
            wake_lock: Mutex::new(()),
            wake_cv: Condvar::new(),
            decoder_wake_lock: Mutex::new(()),
            decoder_wake_cv: Condvar::new(),
            finished_notify,
        }
    }

    #[inline]
    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume_bits
            .store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    #[inline]
    pub fn target_gain(&self) -> f32 {
        perceptual_gain(self.volume(), self.is_muted())
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
        self.notify_output();
        self.notify_decoder();
    }

    pub fn request_stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.notify_output();
        self.notify_decoder();
    }

    pub fn request_flush(&self) {
        self.flush_pending.store(true, Ordering::Release);
        self.notify_output();
    }

    #[inline]
    pub fn position_ms(&self) -> u64 {
        self.position_ms.load(Ordering::Relaxed)
    }

    pub fn set_seek_position(&self, pos_ms: u64) {
        self.base_pos_ms.store(pos_ms, Ordering::Release);
        self.played_frames.store(0, Ordering::Release);
        self.position_ms.store(pos_ms, Ordering::Release);
    }

    #[inline]
    pub fn advance_frames(&self, frames: u64) {
        if frames == 0 {
            return;
        }
        let total_frames = self.played_frames.fetch_add(frames, Ordering::Relaxed) + frames;
        let base = self.base_pos_ms.load(Ordering::Acquire);
        let delta_ms = total_frames.saturating_mul(1000) / self.sample_rate as u64;
        self.position_ms
            .store(base.saturating_add(delta_ms), Ordering::Relaxed);
    }

    pub fn notify_output(&self) {
        let _guard = self.wake_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.wake_cv.notify_all();
    }

    pub fn notify_decoder(&self) {
        let _guard = self
            .decoder_wake_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.decoder_wake_cv.notify_all();
    }

    /// Real-time callback-safe decoder wakeup (never blocks on a mutex).
    #[allow(dead_code)]
    pub fn try_notify_decoder(&self) {
        if let Ok(_guard) = self.decoder_wake_lock.try_lock() {
            self.decoder_wake_cv.notify_all();
        }
    }
}

/// Drains all currently buffered samples out of an `rtrb::Consumer`.
pub(crate) fn drain_ring_consumer(consumer: &mut rtrb::Consumer<f32>) {
    loop {
        let slots = consumer.slots();
        if slots == 0 {
            break;
        }
        match consumer.read_chunk(slots) {
            Ok(chunk) => chunk.commit_all(),
            Err(_) => break,
        }
    }
}

/// Platform-abstracted audio output handle (`Send`).
pub struct AudioOutput {
    #[cfg(target_os = "linux")]
    inner: linux::LinuxOutput,
    #[cfg(target_os = "windows")]
    inner: windows::WindowsOutput,
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    _unsupported: (),
}

impl AudioOutput {
    pub fn start(
        sample_rate: u32,
        consumer: rtrb::Consumer<f32>,
        shared: Arc<PlaybackClock>,
    ) -> Result<Self, YtmError> {
        #[cfg(target_os = "linux")]
        {
            let inner = linux::LinuxOutput::start(sample_rate, consumer, shared)?;
            Ok(Self { inner })
        }
        #[cfg(target_os = "windows")]
        {
            let inner = windows::WindowsOutput::start(sample_rate, consumer, shared)?;
            Ok(Self { inner })
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = (sample_rate, consumer, shared);
            Err(YtmError::Audio(
                "audio output is only supported on Linux and Windows".to_string(),
            ))
        }
    }

    pub fn try_reuse(
        &mut self,
        sample_rate: u32,
        consumer: rtrb::Consumer<f32>,
        shared: Arc<PlaybackClock>,
    ) -> bool {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            self.inner.try_reuse(sample_rate, consumer, shared)
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = (sample_rate, consumer, shared);
            false
        }
    }

    pub fn detach(&mut self) {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        self.inner.detach();
    }

    pub fn pause(&self) {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        self.inner.pause();
    }

    pub fn resume(&self) {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        self.inner.resume();
    }

    pub fn stop(self) {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        self.inner.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perceptual_volume_and_mute_scaling() {
        assert_eq!(perceptual_gain(0.0, false), 0.0);
        assert!((perceptual_gain(0.5, false) - 0.25).abs() < 1e-6);
        assert!((perceptual_gain(0.85, false) - 0.7225).abs() < 1e-6);
        assert_eq!(perceptual_gain(1.0, false), 1.0);

        // Clamping out-of-range inputs
        assert_eq!(perceptual_gain(-0.5, false), 0.0);
        assert_eq!(perceptual_gain(1.5, false), 1.0);

        // Muted always yields exact silence regardless of slider volume
        assert_eq!(perceptual_gain(1.0, true), 0.0);
        assert_eq!(perceptual_gain(0.85, true), 0.0);
    }

    #[test]
    fn gain_smoother_ramps_monotonically_without_overshoot() {
        let mut smoother = GainSmoother::new(48_000, 0.0);
        let mut prev = 0.0f32;
        for _ in 0..600 {
            let g = smoother.next_gain(1.0);
            assert!(g >= prev && g <= 1.0);
            prev = g;
        }
        assert_eq!(prev, 1.0);

        // Ramp back down to muted 0.0
        for _ in 0..600 {
            let g = smoother.next_gain(0.0);
            assert!(g <= prev && g >= 0.0);
            prev = g;
        }
        assert_eq!(prev, 0.0);
    }

    #[test]
    fn linear_resampler_identity_and_upsampling() {
        // 1:1 identity (48 kHz -> 48 kHz)
        let input: Vec<[f32; 2]> = (0..10).map(|i| [i as f32 * 0.1, -(i as f32) * 0.1]).collect();
        let mut idx = 0usize;
        let mut resampler = LinearResampler::new(48_000, 48_000);
        let mut out = Vec::new();
        while let Some((frame, _)) = resampler.next_frame(|| {
            let item = input.get(idx).copied();
            if item.is_some() {
                idx += 1;
            }
            item
        }) {
            out.push(frame);
        }
        assert_eq!(out.len(), 9); // primes 2 frames, yields frames 0..8 cleanly
        for (i, frame) in out.iter().enumerate() {
            assert!((frame[0] - input[i][0]).abs() < 1e-5);
            assert!((frame[1] - input[i][1]).abs() < 1e-5);
        }

        // 2x upsample (24 kHz -> 48 kHz) interpolates midpoints cleanly
        let ramp = [[0.0, 0.0], [1.0, -1.0], [2.0, -2.0]];
        let mut idx = 0usize;
        let mut up = LinearResampler::new(24_000, 48_000);
        let mut upsampled = Vec::new();
        while let Some((frame, _)) = up.next_frame(|| {
            let item = ramp.get(idx).copied();
            if item.is_some() {
                idx += 1;
            }
            item
        }) {
            upsampled.push(frame);
        }
        assert!(upsampled.len() >= 3);
        assert!((upsampled[0][0] - 0.0).abs() < 1e-5);
        assert!((upsampled[1][0] - 0.5).abs() < 1e-5);
        assert!((upsampled[1][1] - (-0.5)).abs() < 1e-5);
        assert!((upsampled[2][0] - 1.0).abs() < 1e-5);

        // 44.1 kHz -> 48 kHz ratio accuracy (~1.0884x frames)
        let src_44k: Vec<[f32; 2]> = (0..4410).map(|i| [(i as f32 / 4410.0), 0.0]).collect();
        let mut idx = 0usize;
        let mut r44_to_48 = LinearResampler::new(44_100, 48_000);
        let mut count = 0usize;
        while let Some((frame, _)) = r44_to_48.next_frame(|| {
            let item = src_44k.get(idx).copied();
            if item.is_some() {
                idx += 1;
            }
            item
        }) {
            assert!(frame[0].is_finite());
            count += 1;
        }
        assert!((4790..=4805).contains(&count), "expected ~4800 frames, got {count}");
    }
}

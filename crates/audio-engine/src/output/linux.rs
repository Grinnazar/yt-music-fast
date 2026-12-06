use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use libloading::Library;
use tracing::{debug, info, warn};
use ytm_core::YtmError;

use super::{drain_ring_consumer, GainSmoother, PlaybackClock};

// PulseAudio simple API ABI constants (<pulse/sample.h>, <pulse/def.h>)
const PA_STREAM_PLAYBACK: c_int = 1;
const PA_SAMPLE_FLOAT32LE: c_int = 5;

#[repr(C)]
struct PaSampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct PaBufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

type PaSimpleNewFn = unsafe extern "C" fn(
    server: *const c_char,
    name: *const c_char,
    dir: c_int,
    dev: *const c_char,
    stream_name: *const c_char,
    ss: *const PaSampleSpec,
    map: *const c_void,
    attr: *const PaBufferAttr,
    error: *mut c_int,
) -> *mut c_void;

type PaSimpleWriteFn = unsafe extern "C" fn(
    s: *mut c_void,
    data: *const c_void,
    bytes: usize,
    error: *mut c_int,
) -> c_int;

type PaSimpleFlushFn = unsafe extern "C" fn(s: *mut c_void, error: *mut c_int) -> c_int;
type PaSimpleDrainFn = unsafe extern "C" fn(s: *mut c_void, error: *mut c_int) -> c_int;
type PaSimpleFreeFn = unsafe extern "C" fn(s: *mut c_void);

struct PulseSimpleBackend {
    handle: *mut c_void,
    pa_simple_write: PaSimpleWriteFn,
    pa_simple_flush: PaSimpleFlushFn,
    pa_simple_drain: PaSimpleDrainFn,
    pa_simple_free: PaSimpleFreeFn,
    // Kept alive for the entire lifetime of `handle` and function pointers; dropped after `Drop::drop`.
    _lib: Library,
}

impl PulseSimpleBackend {
    fn open(sample_rate: u32) -> Result<Self, String> {
        let lib = load_first_library(&[
            "libpulse-simple.so.0",
            "/lib64/libpulse-simple.so.0",
            "/usr/lib/x86_64-linux-gnu/libpulse-simple.so.0",
        ])?;

        unsafe {
            let pa_simple_new: PaSimpleNewFn = *lib
                .get::<PaSimpleNewFn>(b"pa_simple_new\0")
                .map_err(|e| format!("missing pa_simple_new: {e}"))?;
            let pa_simple_write: PaSimpleWriteFn = *lib
                .get::<PaSimpleWriteFn>(b"pa_simple_write\0")
                .map_err(|e| format!("missing pa_simple_write: {e}"))?;
            let pa_simple_flush: PaSimpleFlushFn = *lib
                .get::<PaSimpleFlushFn>(b"pa_simple_flush\0")
                .map_err(|e| format!("missing pa_simple_flush: {e}"))?;
            let pa_simple_drain: PaSimpleDrainFn = *lib
                .get::<PaSimpleDrainFn>(b"pa_simple_drain\0")
                .map_err(|e| format!("missing pa_simple_drain: {e}"))?;
            let pa_simple_free: PaSimpleFreeFn = *lib
                .get::<PaSimpleFreeFn>(b"pa_simple_free\0")
                .map_err(|e| format!("missing pa_simple_free: {e}"))?;

            let spec = PaSampleSpec {
                format: PA_SAMPLE_FLOAT32LE,
                rate: sample_rate,
                channels: 2,
            };

            // ~80ms target buffer length (stereo f32 = 8 bytes/frame).
            let tlength = ((sample_rate as usize * 8 * 80) / 1000).max(4096) as u32;
            let attr = PaBufferAttr {
                maxlength: u32::MAX,
                tlength,
                prebuf: u32::MAX,
                minreq: u32::MAX,
                fragsize: u32::MAX,
            };

            let mut err: c_int = 0;
            let handle = pa_simple_new(
                ptr::null(),
                c"Resona".as_ptr(),
                PA_STREAM_PLAYBACK,
                ptr::null(),
                c"Playback".as_ptr(),
                &spec,
                ptr::null(),
                &attr,
                &mut err,
            );

            if handle.is_null() {
                return Err(format!("pa_simple_new failed with error code {err}"));
            }

            info!(sample_rate, "opened Linux PulseAudio/PipeWire simple output");
            Ok(Self {
                handle,
                pa_simple_write,
                pa_simple_flush,
                pa_simple_drain,
                pa_simple_free,
                _lib: lib,
            })
        }
    }

    fn write(&mut self, samples: &[f32]) -> Result<(), String> {
        let mut err: c_int = 0;
        let bytes = std::mem::size_of_val(samples);
        let rc = unsafe {
            (self.pa_simple_write)(self.handle, samples.as_ptr().cast(), bytes, &mut err)
        };
        if rc < 0 {
            Err(format!("pa_simple_write failed with error code {err}"))
        } else {
            Ok(())
        }
    }

    fn flush(&mut self) {
        let mut err: c_int = 0;
        unsafe {
            let _ = (self.pa_simple_flush)(self.handle, &mut err);
        }
    }

    fn drain(&mut self) {
        let mut err: c_int = 0;
        unsafe {
            let _ = (self.pa_simple_drain)(self.handle, &mut err);
        }
    }
}

impl Drop for PulseSimpleBackend {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                (self.pa_simple_free)(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

// ALSA PCM C ABI constants (<alsa/pcm.h>)
const SND_PCM_STREAM_PLAYBACK: c_int = 0;
const SND_PCM_ACCESS_RW_INTERLEAVED: c_int = 3;
const SND_PCM_FORMAT_S16_LE: c_int = 2;
const SND_PCM_FORMAT_FLOAT_LE: c_int = 14;

type SndPcmOpenFn = unsafe extern "C" fn(
    pcmp: *mut *mut c_void,
    name: *const c_char,
    stream: c_int,
    mode: c_int,
) -> c_int;

type SndPcmSetParamsFn = unsafe extern "C" fn(
    pcm: *mut c_void,
    format: c_int,
    access: c_int,
    channels: c_uint,
    rate: c_uint,
    soft_resample: c_int,
    latency: c_uint,
) -> c_int;

type SndPcmWriteiFn =
    unsafe extern "C" fn(pcm: *mut c_void, buffer: *const c_void, size: c_ulong) -> c_long;
type SndPcmRecoverFn = unsafe extern "C" fn(pcm: *mut c_void, err: c_int, silent: c_int) -> c_int;
type SndPcmDropFn = unsafe extern "C" fn(pcm: *mut c_void) -> c_int;
type SndPcmPrepareFn = unsafe extern "C" fn(pcm: *mut c_void) -> c_int;
type SndPcmDrainFn = unsafe extern "C" fn(pcm: *mut c_void) -> c_int;
type SndPcmCloseFn = unsafe extern "C" fn(pcm: *mut c_void) -> c_int;

struct AlsaBackend {
    handle: *mut c_void,
    use_s16: bool,
    needs_prepare: bool,
    s16_scratch: Vec<i16>,
    snd_pcm_writei: SndPcmWriteiFn,
    snd_pcm_recover: SndPcmRecoverFn,
    snd_pcm_drop: SndPcmDropFn,
    snd_pcm_prepare: SndPcmPrepareFn,
    snd_pcm_drain: SndPcmDrainFn,
    snd_pcm_close: SndPcmCloseFn,
    _lib: Library,
}

impl AlsaBackend {
    fn open(sample_rate: u32) -> Result<Self, String> {
        let lib = load_first_library(&[
            "libasound.so.2",
            "/lib64/libasound.so.2",
            "/usr/lib/x86_64-linux-gnu/libasound.so.2",
        ])?;

        unsafe {
            let snd_pcm_open: SndPcmOpenFn = *lib
                .get::<SndPcmOpenFn>(b"snd_pcm_open\0")
                .map_err(|e| format!("missing snd_pcm_open: {e}"))?;
            let snd_pcm_set_params: SndPcmSetParamsFn = *lib
                .get::<SndPcmSetParamsFn>(b"snd_pcm_set_params\0")
                .map_err(|e| format!("missing snd_pcm_set_params: {e}"))?;
            let snd_pcm_writei: SndPcmWriteiFn = *lib
                .get::<SndPcmWriteiFn>(b"snd_pcm_writei\0")
                .map_err(|e| format!("missing snd_pcm_writei: {e}"))?;
            let snd_pcm_recover: SndPcmRecoverFn = *lib
                .get::<SndPcmRecoverFn>(b"snd_pcm_recover\0")
                .map_err(|e| format!("missing snd_pcm_recover: {e}"))?;
            let snd_pcm_drop: SndPcmDropFn = *lib
                .get::<SndPcmDropFn>(b"snd_pcm_drop\0")
                .map_err(|e| format!("missing snd_pcm_drop: {e}"))?;
            let snd_pcm_prepare: SndPcmPrepareFn = *lib
                .get::<SndPcmPrepareFn>(b"snd_pcm_prepare\0")
                .map_err(|e| format!("missing snd_pcm_prepare: {e}"))?;
            let snd_pcm_drain: SndPcmDrainFn = *lib
                .get::<SndPcmDrainFn>(b"snd_pcm_drain\0")
                .map_err(|e| format!("missing snd_pcm_drain: {e}"))?;
            let snd_pcm_close: SndPcmCloseFn = *lib
                .get::<SndPcmCloseFn>(b"snd_pcm_close\0")
                .map_err(|e| format!("missing snd_pcm_close: {e}"))?;

            let mut handle: *mut c_void = ptr::null_mut();
            let rc = snd_pcm_open(&mut handle, c"default".as_ptr(), SND_PCM_STREAM_PLAYBACK, 0);
            if rc < 0 || handle.is_null() {
                return Err(format!("snd_pcm_open failed with error {rc}"));
            }

            // Try FLOAT_LE first, fallback to S16_LE.
            let mut use_s16 = false;
            let mut set_rc = snd_pcm_set_params(
                handle,
                SND_PCM_FORMAT_FLOAT_LE,
                SND_PCM_ACCESS_RW_INTERLEAVED,
                2,
                sample_rate,
                1,
                80_000,
            );
            if set_rc < 0 {
                use_s16 = true;
                set_rc = snd_pcm_set_params(
                    handle,
                    SND_PCM_FORMAT_S16_LE,
                    SND_PCM_ACCESS_RW_INTERLEAVED,
                    2,
                    sample_rate,
                    1,
                    80_000,
                );
            }
            if set_rc < 0 {
                let _ = snd_pcm_close(handle);
                return Err(format!("snd_pcm_set_params failed with error {set_rc}"));
            }

            info!(sample_rate, use_s16, "opened Linux ALSA fallback output");
            Ok(Self {
                handle,
                use_s16,
                needs_prepare: false,
                s16_scratch: Vec::new(),
                snd_pcm_writei,
                snd_pcm_recover,
                snd_pcm_drop,
                snd_pcm_prepare,
                snd_pcm_drain,
                snd_pcm_close,
                _lib: lib,
            })
        }
    }

    fn write(&mut self, samples: &[f32]) -> Result<(), String> {
        if self.needs_prepare {
            unsafe {
                let _ = (self.snd_pcm_prepare)(self.handle);
            }
            self.needs_prepare = false;
        }

        let total_frames = samples.len() / 2;
        if total_frames == 0 {
            return Ok(());
        }

        if self.use_s16 {
            self.s16_scratch.clear();
            self.s16_scratch.reserve(samples.len());
            for &s in samples {
                let clamped = s.clamp(-1.0, 1.0);
                self.s16_scratch.push((clamped * i16::MAX as f32) as i16);
            }
        }

        let mut written_frames = 0usize;
        while written_frames < total_frames {
            let remaining = (total_frames - written_frames) as c_ulong;
            let rc = unsafe {
                let ptr = if self.use_s16 {
                    self.s16_scratch[written_frames * 2..].as_ptr().cast()
                } else {
                    samples[written_frames * 2..].as_ptr().cast()
                };
                (self.snd_pcm_writei)(self.handle, ptr, remaining)
            };

            if rc < 0 {
                let recovered = unsafe { (self.snd_pcm_recover)(self.handle, rc as c_int, 1) };
                if recovered < 0 {
                    return Err(format!("snd_pcm_writei failed with unrecoverable error {rc}"));
                }
                continue;
            }
            if rc == 0 {
                break;
            }
            written_frames += rc as usize;
        }

        Ok(())
    }

    fn flush(&mut self) {
        unsafe {
            let _ = (self.snd_pcm_drop)(self.handle);
        }
        self.needs_prepare = true;
    }

    fn drain(&mut self) {
        unsafe {
            let _ = (self.snd_pcm_drain)(self.handle);
        }
        self.needs_prepare = true;
    }
}

impl Drop for AlsaBackend {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                let _ = (self.snd_pcm_drop)(self.handle);
                let _ = (self.snd_pcm_close)(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

enum LinuxBackend {
    Pulse(PulseSimpleBackend),
    Alsa(AlsaBackend),
}

impl LinuxBackend {
    fn open(sample_rate: u32) -> Result<Self, YtmError> {
        match PulseSimpleBackend::open(sample_rate) {
            Ok(pulse) => Ok(Self::Pulse(pulse)),
            Err(pulse_err) => {
                debug!(
                    error = %pulse_err,
                    "libpulse-simple unavailable; falling back to libasound.so.2"
                );
                match AlsaBackend::open(sample_rate) {
                    Ok(alsa) => Ok(Self::Alsa(alsa)),
                    Err(alsa_err) => Err(YtmError::Audio(format!(
                        "no Linux audio backend available (pulse: {pulse_err}; alsa: {alsa_err})"
                    ))),
                }
            }
        }
    }

    fn write(&mut self, samples: &[f32]) -> Result<(), String> {
        match self {
            Self::Pulse(p) => p.write(samples),
            Self::Alsa(a) => a.write(samples),
        }
    }

    fn flush(&mut self) {
        match self {
            Self::Pulse(p) => p.flush(),
            Self::Alsa(a) => a.flush(),
        }
    }

    fn drain(&mut self) {
        match self {
            Self::Pulse(p) => p.drain(),
            Self::Alsa(a) => a.drain(),
        }
    }
}

fn load_first_library(candidates: &[&str]) -> Result<Library, String> {
    let mut last_err = String::new();
    for path in candidates {
        match unsafe { Library::new(*path) } {
            Ok(lib) => return Ok(lib),
            Err(e) => last_err = format!("{path}: {e}"),
        }
    }
    Err(last_err)
}

struct LinuxSlotState {
    pending_attach: Option<(rtrb::Consumer<f32>, Arc<PlaybackClock>)>,
    shutdown: bool,
}

struct LinuxOutputSlot {
    state: Mutex<LinuxSlotState>,
    cv: Condvar,
    alive: AtomicBool,
}

pub struct LinuxOutput {
    sample_rate: u32,
    shared: Arc<PlaybackClock>,
    slot: Arc<LinuxOutputSlot>,
    thread: Option<JoinHandle<()>>,
}

impl LinuxOutput {
    pub fn start(
        sample_rate: u32,
        consumer: rtrb::Consumer<f32>,
        shared: Arc<PlaybackClock>,
    ) -> Result<Self, YtmError> {
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), YtmError>>(1);
        let slot = Arc::new(LinuxOutputSlot {
            state: Mutex::new(LinuxSlotState {
                pending_attach: Some((consumer, Arc::clone(&shared))),
                shutdown: false,
            }),
            cv: Condvar::new(),
            alive: AtomicBool::new(true),
        });
        let thread_slot = Arc::clone(&slot);

        let thread = thread::Builder::new()
            .name("ytm-audio-linux".to_string())
            .spawn(move || {
                let mut backend = match LinuxBackend::open(sample_rate) {
                    Ok(b) => {
                        let _ = init_tx.send(Ok(()));
                        b
                    }
                    Err(err) => {
                        thread_slot.alive.store(false, Ordering::Release);
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };

                // 1024 stereo frames (~21.3ms at 48 kHz).
                let mut buf = vec![0.0f32; 1024 * 2];

                'outer: loop {
                    let (mut consumer, thread_shared) = {
                        let mut guard = thread_slot
                            .state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        loop {
                            if guard.shutdown {
                                break 'outer;
                            }
                            if let Some(pair) = guard.pending_attach.take() {
                                break pair;
                            }
                            guard = thread_slot
                                .cv
                                .wait(guard)
                                .unwrap_or_else(|e| e.into_inner());
                        }
                    };

                    let mut smoother =
                        GainSmoother::new(sample_rate, thread_shared.target_gain());
                    let mut was_paused = false;

                    loop {
                        if thread_shared.stopped.load(Ordering::Acquire) {
                            backend.flush();
                            break;
                        }

                        if thread_shared.flush_pending.swap(false, Ordering::AcqRel) {
                            drain_ring_consumer(&mut consumer);
                            backend.flush();
                            thread_shared.notify_decoder();
                        }

                        if thread_shared.paused.load(Ordering::Acquire) {
                            if !was_paused {
                                backend.flush();
                                was_paused = true;
                            }
                            let guard = thread_shared
                                .wake_lock
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            if thread_shared.paused.load(Ordering::Acquire)
                                && !thread_shared.stopped.load(Ordering::Acquire)
                                && !thread_shared.flush_pending.load(Ordering::Acquire)
                            {
                                drop(thread_shared.wake_cv.wait(guard));
                            }
                            continue;
                        }
                        was_paused = false;

                        let avail = consumer.slots();
                        let to_read = (avail & !1).min(buf.len());
                        if to_read == 0 {
                            if thread_shared.decoder_eof.load(Ordering::Acquire) {
                                backend.drain();
                                if !thread_shared.stopped.load(Ordering::Acquire) {
                                    thread_shared.output_finished.store(true, Ordering::Release);
                                    thread_shared.finished_notify.notify_one();
                                }
                                break;
                            }
                            let guard = thread_shared
                                .wake_lock
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            if !thread_shared.stopped.load(Ordering::Acquire)
                                && !thread_shared.paused.load(Ordering::Acquire)
                                && !thread_shared.flush_pending.load(Ordering::Acquire)
                                && consumer.slots() < 2
                            {
                                let _ = thread_shared
                                    .wake_cv
                                    .wait_timeout(guard, Duration::from_millis(5));
                            }
                            continue;
                        }

                        let copied = match consumer.read_chunk(to_read) {
                            Ok(chunk) => {
                                let (s1, s2) = chunk.as_slices();
                                buf[..s1.len()].copy_from_slice(s1);
                                buf[s1.len()..s1.len() + s2.len()].copy_from_slice(s2);
                                let total = s1.len() + s2.len();
                                chunk.commit_all();
                                total
                            }
                            Err(_) => 0,
                        };

                        thread_shared.notify_decoder();

                        if copied >= 2 {
                            let target = thread_shared.target_gain();
                            for frame in buf[..copied].as_chunks_mut::<2>().0 {
                                let g = smoother.next_gain(target);
                                frame[0] = (frame[0] * g).clamp(-1.0, 1.0);
                                frame[1] = (frame[1] * g).clamp(-1.0, 1.0);
                            }

                            if let Err(err) = backend.write(&buf[..copied]) {
                                warn!(error = %err, "Linux audio write error");
                                break 'outer;
                            }
                            thread_shared.advance_frames((copied / 2) as u64);
                        }
                    }
                }

                thread_slot.alive.store(false, Ordering::Release);
            })
            .map_err(|e| YtmError::Audio(format!("failed to spawn Linux audio thread: {e}")))?;

        match init_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                sample_rate,
                shared,
                slot,
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                Err(YtmError::Audio(
                    "Linux audio thread terminated during initialization".to_string(),
                ))
            }
        }
    }

    /// Reuses the already-open PulseAudio/PipeWire/ALSA backend if `sample_rate` matches and
    /// the output thread is healthy, avoiding device teardown/reopen latency on track switches.
    pub fn try_reuse(
        &mut self,
        sample_rate: u32,
        consumer: rtrb::Consumer<f32>,
        shared: Arc<PlaybackClock>,
    ) -> bool {
        if sample_rate != self.sample_rate || !self.slot.alive.load(Ordering::Acquire) {
            return false;
        }
        self.shared.request_stop();
        let mut guard = self.slot.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.shutdown {
            return false;
        }
        guard.pending_attach = Some((consumer, Arc::clone(&shared)));
        drop(guard);
        self.shared = shared;
        self.slot.cv.notify_all();
        true
    }

    /// Detaches the current track's playback clock and flushes hardware buffers while keeping
    /// the audio device warm and parked at 0% CPU for the upcoming track.
    pub fn detach(&mut self) {
        self.shared.request_stop();
        let mut guard = self.slot.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending_attach = None;
    }

    pub fn pause(&self) {
        self.shared.set_paused(true);
    }

    pub fn resume(&self) {
        self.shared.set_paused(false);
    }

    pub fn stop(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        {
            let mut guard = self.slot.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.shutdown = true;
            guard.pending_attach = None;
        }
        self.shared.request_stop();
        self.slot.cv.notify_all();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LinuxOutput {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

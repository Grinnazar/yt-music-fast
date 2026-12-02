use std::io::ErrorKind;
use std::time::Duration;

use symphonia::core::audio::{Channels, SampleBuffer, SignalSpec};
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::{Time, TimeBase};
use tracing::{debug, warn};
use ytm_core::YtmError;

/// Target lock-free `rtrb` ring buffer duration in milliseconds (~200ms cushion for CS2 load).
pub const RING_BUFFER_MS: usize = 200;
/// Maximum consecutive corrupt packets tolerated before aborting decode.
const MAX_CONSECUTIVE_DECODE_ERRORS: usize = 32;

/// Computes an even interleaved stereo `f32` sample count for `RING_BUFFER_MS` at `sample_rate`.
pub fn ring_buffer_capacity_samples(sample_rate: u32) -> usize {
    let sr = sample_rate.max(8_000) as usize;
    let frames = (sr * RING_BUFFER_MS) / 1000;
    // Always an even sample count so stereo (L, R) frame pairs stay aligned.
    (frames * 2).max(4096)
}

/// Pure-Rust Symphonia audio decoder yielding interleaved stereo `f32` PCM samples.
pub struct AudioDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    sample_rate: u32,
    duration_ms: Option<u64>,
    time_base: Option<TimeBase>,
    sample_buf: Option<SampleBuffer<f32>>,
    sample_buf_spec: Option<SignalSpec>,
    sample_buf_capacity: u64,
    consecutive_errors: usize,
}

impl AudioDecoder {
    /// Probes container format, selects the primary audio track, and initializes the codec decoder.
    pub fn open(source: Box<dyn MediaSource>, mime_type: Option<&str>) -> Result<Self, YtmError> {
        let mut hint = Hint::new();
        if let Some(mime) = mime_type {
            let base_mime = mime.split(';').next().unwrap_or(mime).trim().to_lowercase();
            if !base_mime.is_empty() {
                hint.mime_type(&base_mime);
                if let Some(ext) = extension_for_mime(&base_mime) {
                    hint.with_extension(ext);
                }
            }
        }

        let mss = MediaSourceStream::new(source, MediaSourceStreamOptions::default());
        let format_opts = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };
        let meta_opts = MetadataOptions::default();

        let probed = symphonia::default::get_probe()
            .format(&hint, mss, &format_opts, &meta_opts)
            .map_err(|e| YtmError::Audio(format!("failed to probe audio stream: {e}")))?;

        let format = probed.format;

        let track = format
            .default_track()
            .filter(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .or_else(|| {
                format
                    .tracks()
                    .iter()
                    .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            })
            .ok_or_else(|| YtmError::Audio("no supported audio track found".to_string()))?;

        let track_id = track.id;
        let codec_params = track.codec_params.clone();
        let sample_rate = codec_params.sample_rate.unwrap_or(48_000);
        let time_base = codec_params.time_base;

        let duration_ms = match (codec_params.n_frames, time_base) {
            (Some(frames), Some(tb)) => {
                let t = tb.calc_time(frames);
                Some(t.seconds.saturating_mul(1000) + (t.frac * 1000.0).round() as u64)
            }
            (Some(frames), None) if sample_rate > 0 => {
                Some(frames.saturating_mul(1000) / sample_rate as u64)
            }
            _ => None,
        };

        let decoder = symphonia::default::get_codecs()
            .make(&codec_params, &DecoderOptions::default())
            .map_err(|e| YtmError::Audio(format!("failed to create codec decoder: {e}")))?;

        debug!(
            track_id,
            sample_rate,
            ?duration_ms,
            "opened Symphonia audio decoder"
        );

        Ok(Self {
            format,
            decoder,
            track_id,
            sample_rate,
            duration_ms,
            time_base,
            sample_buf: None,
            sample_buf_spec: None,
            sample_buf_capacity: 0,
            consecutive_errors: 0,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn duration_ms(&self) -> Option<u64> {
        self.duration_ms
    }

    /// Seeks to `target_ms` (preferring accurate seek with coarse fallback) and resets the codec.
    ///
    /// Returns the actual seeked timestamp in milliseconds.
    pub fn seek_ms(&mut self, target_ms: u64) -> Result<u64, YtmError> {
        let time = Time::from(Duration::from_millis(target_ms));
        let seeked = match self.format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time,
                track_id: Some(self.track_id),
            },
        ) {
            Ok(s) => s,
            Err(accurate_err) => {
                debug!(
                    target_ms,
                    error = %accurate_err,
                    "accurate seek unsupported/failed; falling back to coarse seek"
                );
                self.format
                    .seek(
                        SeekMode::Coarse,
                        SeekTo::Time {
                            time,
                            track_id: Some(self.track_id),
                        },
                    )
                    .map_err(|e| YtmError::Audio(format!("seek to {target_ms}ms failed: {e}")))?
            }
        };

        self.decoder.reset();
        self.consecutive_errors = 0;

        let actual_ms = if let Some(tb) = self.time_base {
            let t = tb.calc_time(seeked.actual_ts);
            t.seconds.saturating_mul(1000) + (t.frac * 1000.0).round() as u64
        } else if self.sample_rate > 0 {
            seeked.actual_ts.saturating_mul(1000) / self.sample_rate as u64
        } else {
            target_ms
        };

        Ok(actual_ms)
    }

    /// Decodes the next audio packet into interleaved stereo `f32` samples appended to `out`.
    ///
    /// Returns:
    /// - `Ok(true)` when samples were decoded (note: `out` is cleared before writing).
    /// - `Ok(false)` on clean EOF or stream cancellation (`ErrorKind::Interrupted`).
    /// - `Err(_)` on unrecoverable I/O or codec errors.
    pub fn decode_next_stereo(&mut self, out: &mut Vec<f32>) -> Result<bool, YtmError> {
        out.clear();

        loop {
            let packet = match self.format.next_packet() {
                Ok(pkt) => pkt,
                Err(SymphoniaError::IoError(err))
                    if err.kind() == ErrorKind::UnexpectedEof
                        || err.kind() == ErrorKind::Interrupted =>
                {
                    return Ok(false);
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(err) => {
                    return Err(YtmError::Audio(format!("demux packet error: {err}")));
                }
            };

            if packet.track_id() != self.track_id {
                continue;
            }

            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    self.consecutive_errors = 0;
                    let spec = *decoded.spec();
                    let capacity = decoded.capacity() as u64;
                    if capacity == 0 || decoded.frames() == 0 {
                        continue;
                    }

                    // Keep sample rate updated if stream header omitted it.
                    if spec.rate > 0 {
                        self.sample_rate = spec.rate;
                    }

                    let needs_realloc = self.sample_buf.is_none()
                        || self.sample_buf_spec != Some(spec)
                        || self.sample_buf_capacity < capacity;

                    if needs_realloc {
                        self.sample_buf = Some(SampleBuffer::<f32>::new(capacity, spec));
                        self.sample_buf_spec = Some(spec);
                        self.sample_buf_capacity = capacity;
                    }

                    let buf = self.sample_buf.as_mut().expect("sample_buf initialized");
                    buf.copy_interleaved_ref(decoded);
                    convert_to_interleaved_stereo(buf.samples(), spec.channels, out);
                    if !out.is_empty() {
                        return Ok(true);
                    }
                }
                Err(SymphoniaError::DecodeError(msg)) => {
                    self.consecutive_errors += 1;
                    warn!(
                        consecutive = self.consecutive_errors,
                        error = msg,
                        "recoverable decode error; skipping packet"
                    );
                    if self.consecutive_errors >= MAX_CONSECUTIVE_DECODE_ERRORS {
                        return Err(YtmError::Audio(format!(
                            "too many consecutive decode errors: {msg}"
                        )));
                    }
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                }
                Err(SymphoniaError::IoError(err))
                    if err.kind() == ErrorKind::UnexpectedEof
                        || err.kind() == ErrorKind::Interrupted =>
                {
                    return Ok(false);
                }
                Err(err) => {
                    return Err(YtmError::Audio(format!("codec decode error: {err}")));
                }
            }
        }
    }
}

/// Converts interleaved `f32` PCM of any channel layout into interleaved stereo `(L, R)`.
///
/// - 1ch (mono) -> `[s, s]` upmix
/// - 2ch (stereo) -> direct copy
/// - >2ch (surround) -> layout-aware normalized stereo downmix without clipping
pub fn convert_to_interleaved_stereo(interleaved: &[f32], channels: Channels, out: &mut Vec<f32>) {
    out.clear();
    let ch_count = channels.count();
    if ch_count == 0 || interleaved.is_empty() {
        return;
    }

    match ch_count {
        2 => {
            out.extend_from_slice(interleaved);
        }
        1 => {
            out.reserve(interleaved.len() * 2);
            for &s in interleaved {
                out.push(s);
                out.push(s);
            }
        }
        n => {
            let frames = interleaved.len() / n;
            out.reserve(frames * 2);

            // Precompute per-channel (left_weight, right_weight) from Symphonia channel bitmask.
            let mut weights: Vec<(f32, f32)> = Vec::with_capacity(n);
            let mut left_sum = 0.0f32;
            let mut right_sum = 0.0f32;

            for (idx, ch) in channels.iter().enumerate() {
                let (lw, rw) = channel_stereo_weights(ch, idx);
                left_sum += lw;
                right_sum += rw;
                weights.push((lw, rw));
            }

            let norm = left_sum.max(right_sum).max(1.0);
            let inv_norm = 1.0 / norm;

            for frame in interleaved.chunks_exact(n) {
                let mut l = 0.0f32;
                let mut r = 0.0f32;
                for (&sample, &(lw, rw)) in frame.iter().zip(weights.iter()) {
                    l += sample * lw;
                    r += sample * rw;
                }
                out.push((l * inv_norm).clamp(-1.0, 1.0));
                out.push((r * inv_norm).clamp(-1.0, 1.0));
            }
        }
    }
}

fn channel_stereo_weights(ch: Channels, fallback_idx: usize) -> (f32, f32) {
    const SQRT_HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;

    if ch == Channels::FRONT_LEFT {
        (1.0, 0.0)
    } else if ch == Channels::FRONT_RIGHT {
        (0.0, 1.0)
    } else if ch == Channels::FRONT_CENTRE {
        (SQRT_HALF, SQRT_HALF)
    } else if ch == Channels::LFE1 || ch == Channels::LFE2 {
        (0.25, 0.25)
    } else if ch == Channels::REAR_LEFT
        || ch == Channels::SIDE_LEFT
        || ch == Channels::FRONT_LEFT_CENTRE
        || ch == Channels::REAR_LEFT_CENTRE
        || ch == Channels::TOP_FRONT_LEFT
        || ch == Channels::TOP_REAR_LEFT
        || ch == Channels::FRONT_LEFT_WIDE
        || ch == Channels::FRONT_LEFT_HIGH
    {
        (SQRT_HALF, 0.0)
    } else if ch == Channels::REAR_RIGHT
        || ch == Channels::SIDE_RIGHT
        || ch == Channels::FRONT_RIGHT_CENTRE
        || ch == Channels::REAR_RIGHT_CENTRE
        || ch == Channels::TOP_FRONT_RIGHT
        || ch == Channels::TOP_REAR_RIGHT
        || ch == Channels::FRONT_RIGHT_WIDE
        || ch == Channels::FRONT_RIGHT_HIGH
    {
        (0.0, SQRT_HALF)
    } else if ch == Channels::REAR_CENTRE
        || ch == Channels::TOP_CENTRE
        || ch == Channels::TOP_FRONT_CENTRE
        || ch == Channels::TOP_REAR_CENTRE
    {
        (0.5, 0.5)
    } else if fallback_idx.is_multiple_of(2) {
        (SQRT_HALF, 0.0)
    } else {
        (0.0, SQRT_HALF)
    }
}

fn extension_for_mime(base_mime: &str) -> Option<&'static str> {
    match base_mime {
        "audio/mp4" | "audio/x-m4a" | "audio/aac" => Some("m4a"),
        "audio/webm" => Some("webm"),
        "audio/x-matroska" => Some("mka"),
        "audio/ogg" | "application/ogg" => Some("ogg"),
        "audio/mpeg" | "audio/mp3" => Some("mp3"),
        "audio/wav" | "audio/x-wav" | "audio/wave" => Some("wav"),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    fn wrap_atom(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let size = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(size as usize);
        out.extend_from_slice(&size.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }

    fn wrap_full_atom(fourcc: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
        let mut body = Vec::with_capacity(4 + payload.len());
        body.push(version);
        body.extend_from_slice(&flags.to_be_bytes()[1..4]);
        body.extend_from_slice(payload);
        wrap_atom(fourcc, &body)
    }

    /// Builds a valid in-memory ISO-BMFF MP4 (`isomp4`) containing `sowt` (16-bit LE PCM) audio.
    pub(crate) fn build_pcm16_mp4(sample_rate: u32, channels: u16, frames: &[[i16; 2]]) -> Vec<u8> {
        let total_frames = frames.len() as u32;
        let bytes_per_frame = (channels as u32) * 2;
        let frames_per_chunk = 1_024u32.min(total_frames.max(1));
        let num_chunks = total_frames.div_ceil(frames_per_chunk);

        let mut pcm_bytes = Vec::with_capacity((total_frames * bytes_per_frame) as usize);
        for frame in frames {
            pcm_bytes.extend_from_slice(&frame[0].to_le_bytes());
            if channels == 2 {
                pcm_bytes.extend_from_slice(&frame[1].to_le_bytes());
            }
        }

        // ftyp
        let mut ftyp_payload = Vec::new();
        ftyp_payload.extend_from_slice(b"M4A ");
        ftyp_payload.extend_from_slice(&0u32.to_be_bytes());
        ftyp_payload.extend_from_slice(b"M4A isomqt  ");
        let ftyp = wrap_atom(b"ftyp", &ftyp_payload);

        let build_moov = |mdat_data_offset: u32| -> Vec<u8> {
            // mvhd (version 0: 96 bytes after version/flags)
            let mut mvhd_payload = Vec::new();
            mvhd_payload.extend_from_slice(&0u32.to_be_bytes()); // creation_time
            mvhd_payload.extend_from_slice(&0u32.to_be_bytes()); // modification_time
            mvhd_payload.extend_from_slice(&sample_rate.to_be_bytes()); // timescale
            mvhd_payload.extend_from_slice(&total_frames.to_be_bytes()); // duration
            mvhd_payload.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate 1.0
            mvhd_payload.extend_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
            mvhd_payload.extend_from_slice(&[0u8; 10]); // reserved
            // unity matrix (36 bytes)
            let matrix: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];
            for m in matrix {
                mvhd_payload.extend_from_slice(&m.to_be_bytes());
            }
            mvhd_payload.extend_from_slice(&[0u8; 24]); // pre_defined
            mvhd_payload.extend_from_slice(&2u32.to_be_bytes()); // next_track_id
            let mvhd = wrap_full_atom(b"mvhd", 0, 0, &mvhd_payload);

            // tkhd (version 0)
            let mut tkhd_payload = Vec::new();
            tkhd_payload.extend_from_slice(&0u32.to_be_bytes()); // creation
            tkhd_payload.extend_from_slice(&0u32.to_be_bytes()); // modification
            tkhd_payload.extend_from_slice(&1u32.to_be_bytes()); // track_id
            tkhd_payload.extend_from_slice(&0u32.to_be_bytes()); // reserved
            tkhd_payload.extend_from_slice(&total_frames.to_be_bytes()); // duration
            tkhd_payload.extend_from_slice(&[0u8; 8]); // reserved
            tkhd_payload.extend_from_slice(&0u16.to_be_bytes()); // layer
            tkhd_payload.extend_from_slice(&0u16.to_be_bytes()); // alternate_group
            tkhd_payload.extend_from_slice(&0x0100u16.to_be_bytes()); // volume
            tkhd_payload.extend_from_slice(&0u16.to_be_bytes()); // reserved
            for m in matrix {
                tkhd_payload.extend_from_slice(&m.to_be_bytes());
            }
            tkhd_payload.extend_from_slice(&0u32.to_be_bytes()); // width
            tkhd_payload.extend_from_slice(&0u32.to_be_bytes()); // height
            let tkhd = wrap_full_atom(b"tkhd", 0, 3, &tkhd_payload);

            // mdhd (version 0)
            let mut mdhd_payload = Vec::new();
            mdhd_payload.extend_from_slice(&0u32.to_be_bytes()); // creation
            mdhd_payload.extend_from_slice(&0u32.to_be_bytes()); // modification
            mdhd_payload.extend_from_slice(&sample_rate.to_be_bytes()); // timescale
            mdhd_payload.extend_from_slice(&total_frames.to_be_bytes()); // duration
            mdhd_payload.extend_from_slice(&0x55C4u16.to_be_bytes()); // language "und"
            mdhd_payload.extend_from_slice(&0u16.to_be_bytes()); // pre_defined
            let mdhd = wrap_full_atom(b"mdhd", 0, 0, &mdhd_payload);

            // hdlr
            let mut hdlr_payload = Vec::new();
            hdlr_payload.extend_from_slice(&0u32.to_be_bytes()); // pre_defined
            hdlr_payload.extend_from_slice(b"soun"); // handler_type
            hdlr_payload.extend_from_slice(&[0u8; 12]); // reserved
            hdlr_payload.push(0); // name
            let hdlr = wrap_full_atom(b"hdlr", 0, 0, &hdlr_payload);

            // smhd
            let smhd = wrap_full_atom(b"smhd", 0, 0, &[0u8; 4]);

            // stsd -> sowt (version 0 AudioSampleEntry)
            let mut sowt_payload = Vec::new();
            sowt_payload.extend_from_slice(&[0u8; 6]); // reserved
            sowt_payload.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
            sowt_payload.extend_from_slice(&0u16.to_be_bytes()); // version 0
            sowt_payload.extend_from_slice(&[0u8; 6]); // revision + vendor
            sowt_payload.extend_from_slice(&channels.to_be_bytes()); // channel_count
            sowt_payload.extend_from_slice(&16u16.to_be_bytes()); // sample_size = 16 bits
            sowt_payload.extend_from_slice(&[0u8; 4]); // compression_id + packet_size
            sowt_payload.extend_from_slice(&(sample_rate << 16).to_be_bytes()); // 16.16 fixed-point
            let sowt = wrap_atom(b"sowt", &sowt_payload);

            let mut stsd_payload = Vec::new();
            stsd_payload.extend_from_slice(&1u32.to_be_bytes()); // entry_count
            stsd_payload.extend_from_slice(&sowt);
            let stsd = wrap_full_atom(b"stsd", 0, 0, &stsd_payload);

            // stts: all samples have delta 1 (in sample_rate timescale)
            let mut stts_payload = Vec::new();
            stts_payload.extend_from_slice(&1u32.to_be_bytes()); // entry_count
            stts_payload.extend_from_slice(&total_frames.to_be_bytes());
            stts_payload.extend_from_slice(&1u32.to_be_bytes());
            let stts = wrap_full_atom(b"stts", 0, 0, &stts_payload);

            // stsc: chunks of frames_per_chunk (plus final short chunk if remainder > 0)
            let full_chunks = total_frames / frames_per_chunk;
            let remainder = total_frames % frames_per_chunk;
            let mut stsc_entries = Vec::new();
            if full_chunks > 0 {
                stsc_entries.push((1u32, frames_per_chunk, 1u32));
            }
            if remainder > 0 {
                stsc_entries.push((full_chunks + 1, remainder, 1u32));
            }
            let mut stsc_payload = Vec::new();
            stsc_payload.extend_from_slice(&(stsc_entries.len() as u32).to_be_bytes());
            for (first_chunk, spc, sdi) in stsc_entries {
                stsc_payload.extend_from_slice(&first_chunk.to_be_bytes());
                stsc_payload.extend_from_slice(&spc.to_be_bytes());
                stsc_payload.extend_from_slice(&sdi.to_be_bytes());
            }
            let stsc = wrap_full_atom(b"stsc", 0, 0, &stsc_payload);

            // stsz: constant sample_size = bytes_per_frame
            let mut stsz_payload = Vec::new();
            stsz_payload.extend_from_slice(&bytes_per_frame.to_be_bytes());
            stsz_payload.extend_from_slice(&total_frames.to_be_bytes());
            let stsz = wrap_full_atom(b"stsz", 0, 0, &stsz_payload);

            // stco: byte offsets for each chunk inside mdat
            let mut stco_payload = Vec::new();
            stco_payload.extend_from_slice(&num_chunks.to_be_bytes());
            for chunk_i in 0..num_chunks {
                let offset = mdat_data_offset + chunk_i * frames_per_chunk * bytes_per_frame;
                stco_payload.extend_from_slice(&offset.to_be_bytes());
            }
            let stco = wrap_full_atom(b"stco", 0, 0, &stco_payload);

            let mut stbl_payload = Vec::new();
            stbl_payload.extend_from_slice(&stsd);
            stbl_payload.extend_from_slice(&stts);
            stbl_payload.extend_from_slice(&stsc);
            stbl_payload.extend_from_slice(&stsz);
            stbl_payload.extend_from_slice(&stco);
            let stbl = wrap_atom(b"stbl", &stbl_payload);

            let mut minf_payload = Vec::new();
            minf_payload.extend_from_slice(&smhd);
            minf_payload.extend_from_slice(&stbl);
            let minf = wrap_atom(b"minf", &minf_payload);

            let mut mdia_payload = Vec::new();
            mdia_payload.extend_from_slice(&mdhd);
            mdia_payload.extend_from_slice(&hdlr);
            mdia_payload.extend_from_slice(&minf);
            let mdia = wrap_atom(b"mdia", &mdia_payload);

            let mut trak_payload = Vec::new();
            trak_payload.extend_from_slice(&tkhd);
            trak_payload.extend_from_slice(&mdia);
            let trak = wrap_atom(b"trak", &trak_payload);

            let mut moov_payload = Vec::new();
            moov_payload.extend_from_slice(&mvhd);
            moov_payload.extend_from_slice(&trak);
            wrap_atom(b"moov", &moov_payload)
        };

        // Two-pass so stco offsets point directly to mdat payload.
        let dummy_moov = build_moov(0);
        let mdat_data_offset = (ftyp.len() + dummy_moov.len() + 8) as u32;
        let moov = build_moov(mdat_data_offset);
        let mdat = wrap_atom(b"mdat", &pcm_bytes);

        let mut mp4 = Vec::with_capacity(ftyp.len() + moov.len() + mdat.len());
        mp4.extend_from_slice(&ftyp);
        mp4.extend_from_slice(&moov);
        mp4.extend_from_slice(&mdat);
        mp4
    }

    #[test]
    fn decodes_in_memory_stereo_pcm_mp4_and_seeks_accurately() {
        let sample_rate = 44_100u32;
        let total_frames = sample_rate as usize; // 1.0 second
        let mut frames = Vec::with_capacity(total_frames);
        for i in 0..total_frames {
            // Distinct signature in first half vs second half to verify seek accuracy.
            let val: i16 = if i < total_frames / 2 { 8_000 } else { -12_000 };
            frames.push([val, -val]);
        }

        let mp4 = build_pcm16_mp4(sample_rate, 2, &frames);
        let mut decoder =
            AudioDecoder::open(Box::new(Cursor::new(mp4)), Some("audio/mp4")).expect("open mp4");
        assert_eq!(decoder.sample_rate(), sample_rate);
        assert_eq!(decoder.duration_ms(), Some(1_000));

        let mut all_samples = Vec::new();
        let mut chunk = Vec::new();
        while decoder.decode_next_stereo(&mut chunk).expect("decode") {
            all_samples.extend_from_slice(&chunk);
        }

        assert_eq!(all_samples.len(), total_frames * 2);
        // First frame matches +8000 / -8000 normalized to f32.
        assert!((all_samples[0] - (8_000.0 / 32_768.0)).abs() < 0.001);
        assert!((all_samples[1] - (-8_000.0 / 32_768.0)).abs() < 0.001);
        // Last frame matches -12000 / +12000 normalized to f32.
        let last_l = all_samples[all_samples.len() - 2];
        let last_r = all_samples[all_samples.len() - 1];
        assert!((last_l - (-12_000.0 / 32_768.0)).abs() < 0.001);
        assert!((last_r - (12_000.0 / 32_768.0)).abs() < 0.001);

        // Seek to 600ms (inside second half) and verify decoded samples come from second half.
        let actual_ms = decoder.seek_ms(600).expect("seek to 600ms");
        assert!((550..=650).contains(&actual_ms), "actual_ms={actual_ms}");

        let got_more = decoder.decode_next_stereo(&mut chunk).expect("decode after seek");
        assert!(got_more && !chunk.is_empty());
        assert!(
            (chunk[0] - (-12_000.0 / 32_768.0)).abs() < 0.001,
            "expected second-half negative left sample, got {}",
            chunk[0]
        );
    }

    #[test]
    fn decodes_mono_pcm_mp4_and_upmixes_to_stereo() {
        let sample_rate = 24_000u32;
        let frames: Vec<[i16; 2]> = (0..1_200).map(|i| [(i as i16) * 10, 0]).collect();
        let mp4 = build_pcm16_mp4(sample_rate, 1, &frames);

        let mut decoder =
            AudioDecoder::open(Box::new(Cursor::new(mp4)), Some("audio/mp4")).expect("open mono");
        let mut out = Vec::new();
        let mut total = Vec::new();
        while decoder.decode_next_stereo(&mut out).expect("decode mono") {
            total.extend_from_slice(&out);
        }

        assert_eq!(total.len(), frames.len() * 2);
        for stereo in total.as_chunks::<2>().0 {
            assert_eq!(stereo[0], stereo[1], "mono upmix must duplicate L == R");
        }
    }

    #[test]
    fn downmixes_5_1_surround_without_clipping() {
        let layout = Channels::FRONT_LEFT
            | Channels::FRONT_RIGHT
            | Channels::FRONT_CENTRE
            | Channels::LFE1
            | Channels::REAR_LEFT
            | Channels::REAR_RIGHT;
        assert_eq!(layout.count(), 6);

        // Full-scale signals on all 6 channels.
        let input = vec![1.0f32, 1.0, 1.0, 1.0, 1.0, 1.0, -1.0, 0.5, 0.0, 0.0, -0.5, 0.5];
        let mut out = Vec::new();
        convert_to_interleaved_stereo(&input, layout, &mut out);

        assert_eq!(out.len(), 4);
        for &s in &out {
            assert!((-1.0..=1.0).contains(&s), "sample clipped: {s}");
        }
        assert!((out[0] - 1.0).abs() < 0.001);
        assert!((out[1] - 1.0).abs() < 0.001);
        // Second frame has negative left channels and positive right channels.
        assert!(out[2] < 0.0);
        assert!(out[3] > 0.0);
    }

    #[test]
    fn ring_buffer_sizing_is_even_and_within_150_to_250ms() {
        for sr in [44_100u32, 48_000] {
            let cap = ring_buffer_capacity_samples(sr);
            assert_eq!(cap % 2, 0);
            let ms = (cap / 2) * 1000 / sr as usize;
            assert!((150..=250).contains(&ms), "sr={sr}, ms={ms}");
        }
    }
}

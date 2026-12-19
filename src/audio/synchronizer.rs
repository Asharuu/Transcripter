//! Audio Synchronizer: Downmixes multi-channel audio, resamples to 16kHz 16-bit Mono PCM,
//! encodes WAV containers via `hound`, computes normalized RMS meters, and maintains
//! chronological ordering across independent Microphone and System Audio streams.

use hound::{SampleFormat, WavSpec, WavWriter};
use std::io::Cursor;

use crate::core::speaker_manager::ChannelOrigin;

pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Downmix interleaved `f32` samples (`[-1.0, 1.0]`) and linearly resample to 16kHz `i16` mono.
pub fn pcm_f32_to_16k_mono(samples: &[f32], source_sample_rate: u32, source_channels: u16) -> Vec<i16> {
    if samples.is_empty() || source_sample_rate == 0 || source_channels == 0 {
        return Vec::new();
    }

    let ch = source_channels as usize;
    let frames = samples.len() / ch;
    if frames == 0 {
        return Vec::new();
    }

    let mut mono = Vec::with_capacity(frames);
    if ch == 1 {
        for &s in &samples[..frames] {
            mono.push(s.clamp(-1.0, 1.0));
        }
    } else {
        let inv_ch = 1.0 / (ch as f32);
        for f in 0..frames {
            let base = f * ch;
            let mut sum = 0.0f32;
            for c in 0..ch {
                sum += samples[base + c];
            }
            mono.push((sum * inv_ch).clamp(-1.0, 1.0));
        }
    }

    let resampled = resample_mono_f32(&mono, source_sample_rate, TARGET_SAMPLE_RATE);
    resampled
        .into_iter()
        .map(|s| (s * 32767.0).clamp(-32768.0, 32767.0) as i16)
        .collect()
}

/// Downmix interleaved `i16` samples and linearly resample to 16kHz `i16` mono.
pub fn pcm_i16_to_16k_mono(samples: &[i16], source_sample_rate: u32, source_channels: u16) -> Vec<i16> {
    if samples.is_empty() || source_sample_rate == 0 || source_channels == 0 {
        return Vec::new();
    }
    if source_sample_rate == TARGET_SAMPLE_RATE && source_channels == 1 {
        return samples.to_vec();
    }
    let f32_samples: Vec<f32> = samples.iter().map(|&s| (s as f32) / 32768.0).collect();
    pcm_f32_to_16k_mono(&f32_samples, source_sample_rate, source_channels)
}

/// Linear interpolation resampler for mono f32 audio.
pub fn resample_mono_f32(mono: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if mono.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return mono.to_vec();
    }

    let ratio = (src_rate as f64) / (dst_rate as f64);
    let out_len = ((mono.len() as f64) / ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);

    for i in 0..out_len {
        let src_pos = (i as f64) * ratio;
        let idx = src_pos.floor() as usize;
        let frac = (src_pos - (idx as f64)) as f32;
        if idx + 1 < mono.len() {
            let s = mono[idx] * (1.0 - frac) + mono[idx + 1] * frac;
            out.push(s);
        } else {
            out.push(*mono.last().unwrap_or(&0.0));
        }
    }
    out
}

/// Generate 16kHz 16-bit mono silence samples for the given duration in seconds.
pub fn generate_silence(sample_rate: u32, duration_seconds: f64) -> Vec<i16> {
    let count = ((sample_rate as f64) * duration_seconds.max(0.0)).round() as usize;
    vec![0i16; count]
}

/// Compute raw Root Mean Square (RMS) energy of 16-bit PCM samples (`0.0..=32768.0`).
pub fn calculate_rms_raw(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let v = s as f64;
            v * v
        })
        .sum();
    (sum_sq / (samples.len() as f64)).sqrt() as f32
}

/// Compute normalized RMS volume (`0.0..=1.0`) calibrated for voice VU meters.
pub fn calculate_rms_normalized(samples: &[i16]) -> f32 {
    let raw = calculate_rms_raw(samples);
    (raw / 8000.0).clamp(0.0, 1.0)
}

/// Encode 16-bit mono PCM samples into an in-memory WAV container using `hound`.
pub fn encode_wav_pcm16(samples: &[i16], sample_rate: u32) -> Result<Vec<u8>, String> {
    let spec = WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::with_capacity(44 + samples.len() * 2));
    {
        let mut writer =
            WavWriter::new(&mut cursor, spec).map_err(|e| format!("WAV init error: {e}"))?;
        for &sample in samples {
            writer
                .write_sample(sample)
                .map_err(|e| format!("WAV write error: {e}"))?;
        }
        writer
            .finalize()
            .map_err(|e| format!("WAV finalize error: {e}"))?;
    }
    Ok(cursor.into_inner())
}

/// A chronologically timestamped transcript entry produced by either channel.
#[derive(Debug, Clone, PartialEq)]
pub struct SyncedTranscriptItem {
    pub channel: ChannelOrigin,
    pub speaker: String,
    pub text: String,
    pub start_time: f64,
    pub end_time: f64,
}

/// Maintains chronological ordering across concurrent Mic ("You") and System ("Remote") streams.
#[derive(Debug, Default)]
pub struct StreamSynchronizer {
    pending: Vec<SyncedTranscriptItem>,
}

impl StreamSynchronizer {
    pub fn new() -> Self {
        Self {
            pending: Vec::new(),
        }
    }

    pub fn push(&mut self, item: SyncedTranscriptItem) {
        self.pending.push(item);
        self.pending.sort_by(|a, b| {
            a.start_time
                .partial_cmp(&b.start_time)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    a.end_time
                        .partial_cmp(&b.end_time)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });
    }

    /// Drains all items currently queued in strict chronological `start_time` order.
    pub fn drain_ordered(&mut self) -> Vec<SyncedTranscriptItem> {
        std::mem::take(&mut self.pending)
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hound::WavReader;

    #[test]
    fn stereo_48k_downmixes_and_resamples_to_16k_mono() {
        // 1 second of 48kHz stereo: left = +0.5, right = +0.5 -> mono = +0.5
        let frames = 48_000;
        let mut stereo = Vec::with_capacity(frames * 2);
        for _ in 0..frames {
            stereo.push(0.5f32);
            stereo.push(0.5f32);
        }
        let mono_16k = pcm_f32_to_16k_mono(&stereo, 48_000, 2);
        assert_eq!(mono_16k.len(), 16_000);
        assert!((mono_16k[100] as i32 - 16383).abs() <= 2);
    }

    #[test]
    fn wav_encoding_round_trips_via_hound() {
        let samples: Vec<i16> = (0..1600)
            .map(|i| ((i as f32 * 0.1).sin() * 10000.0) as i16)
            .collect();
        let wav_bytes = encode_wav_pcm16(&samples, TARGET_SAMPLE_RATE).expect("encode wav");
        assert_eq!(&wav_bytes[0..4], b"RIFF");
        assert_eq!(&wav_bytes[8..12], b"WAVE");

        let reader = WavReader::new(Cursor::new(wav_bytes)).expect("read wav");
        let spec = reader.spec();
        assert_eq!(spec.channels, 1);
        assert_eq!(spec.sample_rate, TARGET_SAMPLE_RATE);
        assert_eq!(spec.bits_per_sample, 16);
        let decoded: Vec<i16> = reader.into_samples::<i16>().map(|s| s.unwrap()).collect();
        assert_eq!(decoded, samples);
    }

    #[test]
    fn rms_meter_handles_silence_and_loud_signal() {
        let silence = generate_silence(TARGET_SAMPLE_RATE, 0.05);
        assert_eq!(calculate_rms_raw(&silence), 0.0);
        assert_eq!(calculate_rms_normalized(&silence), 0.0);

        let loud = vec![16000i16; 480];
        assert!((calculate_rms_raw(&loud) - 16000.0).abs() < 1.0);
        assert_eq!(calculate_rms_normalized(&loud), 1.0);
    }

    #[test]
    fn stream_synchronizer_orders_interleaved_mic_and_system_streams() {
        let mut sync = StreamSynchronizer::new();
        // Remote response finishes slightly earlier even though Local spoke first
        sync.push(SyncedTranscriptItem {
            channel: ChannelOrigin::RemoteSystem,
            speaker: "Speaker 2 (Remote)".to_string(),
            text: "Second utterance".to_string(),
            start_time: 5.2,
            end_time: 7.0,
        });
        sync.push(SyncedTranscriptItem {
            channel: ChannelOrigin::LocalMic,
            speaker: "Speaker 1 (You)".to_string(),
            text: "First utterance".to_string(),
            start_time: 1.0,
            end_time: 3.5,
        });
        sync.push(SyncedTranscriptItem {
            channel: ChannelOrigin::LocalMic,
            speaker: "Speaker 1 (You)".to_string(),
            text: "Third utterance".to_string(),
            start_time: 8.0,
            end_time: 10.0,
        });

        let ordered = sync.drain_ordered();
        assert_eq!(ordered.len(), 3);
        assert_eq!(ordered[0].text, "First utterance");
        assert_eq!(ordered[1].text, "Second utterance");
        assert_eq!(ordered[2].text, "Third utterance");
    }
}

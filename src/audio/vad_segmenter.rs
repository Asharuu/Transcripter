//! Energy/RMS-based Adaptive Voice Activity Detection (VAD) & Speech Segmentation Engine.
//!
//! Includes a configurable pre-roll ring buffer so initial syllables prior to voice-onset
//! confirmation are never clipped, plus natural pause emission and hard maximum segment cuts.

use std::collections::VecDeque;

use crate::audio::synchronizer::calculate_rms_raw;
use crate::core::speaker_manager::ChannelOrigin;

#[derive(Debug, Clone, PartialEq)]
pub struct SpeechSegment {
    pub channel: ChannelOrigin,
    pub speaker_label: String,
    pub pcm_samples: Vec<i16>,
    pub sample_rate: u32,
    pub start_time: f64,
    pub end_time: f64,
}

impl SpeechSegment {
    pub fn duration(&self) -> f64 {
        (self.end_time - self.start_time).max(0.0)
    }

    pub fn sample_duration(&self) -> f64 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        (self.pcm_samples.len() as f64) / (self.sample_rate as f64)
    }
}

#[derive(Debug, Clone)]
pub struct VadConfig {
    pub sample_rate: u32,
    pub silence_threshold_sec: f64,
    pub min_segment_sec: f64,
    pub max_segment_sec: f64,
    pub energy_threshold: f32,
    pub pre_roll_ms: u32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            sample_rate: 16_000,
            silence_threshold_sec: 1.5,
            min_segment_sec: 5.0,
            max_segment_sec: 25.0,
            energy_threshold: 300.0,
            pre_roll_ms: 300,
        }
    }
}

/// Detects speech boundaries and aggregates audio frames into optimal STT segments.
pub struct AdaptiveVADSegmenter {
    pub channel: ChannelOrigin,
    pub speaker_label: String,
    pub config: VadConfig,

    buffer: Vec<i16>,
    pre_roll: VecDeque<(Vec<i16>, f64)>,
    pre_roll_samples: usize,
    max_pre_roll_samples: usize,

    current_speech_start: f64,
    last_speech_time: f64,
    is_speaking: bool,
    consecutive_speech_frames: u32,
    consecutive_silence_frames: u32,
}

impl AdaptiveVADSegmenter {
    pub fn new(channel: ChannelOrigin, speaker_label: impl Into<String>, config: VadConfig) -> Self {
        let max_pre_roll_samples =
            ((config.sample_rate as usize) * (config.pre_roll_ms as usize)) / 1000;
        Self {
            channel,
            speaker_label: speaker_label.into(),
            config,
            buffer: Vec::new(),
            pre_roll: VecDeque::new(),
            pre_roll_samples: 0,
            max_pre_roll_samples,
            current_speech_start: 0.0,
            last_speech_time: 0.0,
            is_speaking: false,
            consecutive_speech_frames: 0,
            consecutive_silence_frames: 0,
        }
    }

    pub fn update_config(&mut self, config: VadConfig) {
        self.max_pre_roll_samples =
            ((config.sample_rate as usize) * (config.pre_roll_ms as usize)) / 1000;
        self.config = config;
    }

    pub fn reset(&mut self) {
        self.buffer.clear();
        self.pre_roll.clear();
        self.pre_roll_samples = 0;
        self.current_speech_start = 0.0;
        self.last_speech_time = 0.0;
        self.is_speaking = false;
        self.consecutive_speech_frames = 0;
        self.consecutive_silence_frames = 0;
    }

    /// Process a 16kHz 16-bit mono PCM frame and return a ready `SpeechSegment` if boundary reached.
    pub fn process_frame(&mut self, pcm_frame: &[i16], current_time: f64) -> Option<SpeechSegment> {
        if pcm_frame.is_empty() {
            return None;
        }

        let rms = calculate_rms_raw(pcm_frame);
        let is_voice = rms > self.config.energy_threshold;

        if is_voice {
            self.consecutive_speech_frames += 1;
            self.consecutive_silence_frames = 0;
            self.last_speech_time = current_time;

            if !self.is_speaking && self.consecutive_speech_frames >= 3 {
                // Confirmed speech onset: prepend pre-roll ring buffer so initial syllables aren't clipped
                self.is_speaking = true;
                if let Some((_, first_ts)) = self.pre_roll.front() {
                    if self.current_speech_start <= 0.0 || *first_ts < self.current_speech_start {
                        self.current_speech_start = *first_ts;
                    }
                }
                while let Some((chunk, _)) = self.pre_roll.pop_front() {
                    self.buffer.extend_from_slice(&chunk);
                }
                self.pre_roll_samples = 0;

                if self.current_speech_start <= 0.0 {
                    self.current_speech_start = current_time;
                }
            }
        } else {
            self.consecutive_silence_frames += 1;
            self.consecutive_speech_frames = 0;
        }

        if self.is_speaking {
            self.buffer.extend_from_slice(pcm_frame);
        } else {
            // Maintain bounded pre-roll ring buffer while idle/waiting for confirmation
            if self.max_pre_roll_samples > 0 {
                self.pre_roll.push_back((pcm_frame.to_vec(), current_time));
                self.pre_roll_samples += pcm_frame.len();
                while self.pre_roll_samples > self.max_pre_roll_samples {
                    if let Some((evicted, _)) = self.pre_roll.pop_front() {
                        self.pre_roll_samples = self.pre_roll_samples.saturating_sub(evicted.len());
                    } else {
                        break;
                    }
                }
            } else if self.consecutive_speech_frames > 0 {
                if self.current_speech_start <= 0.0 {
                    self.current_speech_start = current_time;
                }
                self.buffer.extend_from_slice(pcm_frame);
            }
        }

        if !self.is_speaking {
            return None;
        }

        let buffer_duration = (self.buffer.len() as f64) / (self.config.sample_rate as f64);
        let silence_duration = (current_time - self.last_speech_time).max(0.0);

        let natural_pause_ready = silence_duration >= self.config.silence_threshold_sec
            && buffer_duration >= self.config.min_segment_sec;

        let hard_limit_exceeded = buffer_duration >= self.config.max_segment_sec;

        if natural_pause_ready || hard_limit_exceeded {
            return Some(self.emit_segment(current_time));
        }

        None
    }

    /// Force-flush any buffered speech (called on recording PAUSE or STOP/END).
    /// Emits a segment if at least 1.0 second of speech was accumulated.
    pub fn flush(&mut self, current_time: f64) -> Option<SpeechSegment> {
        if self.buffer.is_empty() {
            self.reset();
            return None;
        }

        let buffer_duration = (self.buffer.len() as f64) / (self.config.sample_rate as f64);
        if buffer_duration >= 1.0 {
            Some(self.emit_segment(current_time))
        } else {
            self.reset();
            None
        }
    }

    fn emit_segment(&mut self, end_time: f64) -> SpeechSegment {
        let pcm_samples = std::mem::take(&mut self.buffer);
        let buffer_duration = (pcm_samples.len() as f64) / (self.config.sample_rate as f64);

        let mut start_time = self.current_speech_start;
        if start_time <= 0.0 || start_time > end_time {
            start_time = (end_time - buffer_duration).max(0.0);
        }

        let segment = SpeechSegment {
            channel: self.channel,
            speaker_label: self.speaker_label.clone(),
            pcm_samples,
            sample_rate: self.config.sample_rate,
            start_time,
            end_time,
        };
        self.reset();
        segment
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn sine_frame(duration_sec: f64, sample_rate: u32, amp: f32) -> Vec<i16> {
        let n = (sample_rate as f64 * duration_sec).round() as usize;
        (0..n)
            .map(|i| {
                let t = (i as f32) / (sample_rate as f32);
                (amp * (2.0 * PI * 440.0 * t).sin()) as i16
            })
            .collect()
    }

    fn silence_frame(duration_sec: f64, sample_rate: u32) -> Vec<i16> {
        vec![0i16; (sample_rate as f64 * duration_sec).round() as usize]
    }

    #[test]
    fn pure_silence_never_emits_segment() {
        let mut vad = AdaptiveVADSegmenter::new(
            ChannelOrigin::LocalMic,
            "Speaker 1 (You)",
            VadConfig {
                min_segment_sec: 3.0,
                max_segment_sec: 10.0,
                ..VadConfig::default()
            },
        );
        let frame = silence_frame(0.03, 16_000);
        for i in 0..120 {
            assert!(vad.process_frame(&frame, i as f64 * 0.03).is_none());
        }
    }

    #[test]
    fn speech_followed_by_pause_emits_with_preroll() {
        let mut vad = AdaptiveVADSegmenter::new(
            ChannelOrigin::LocalMic,
            "Speaker 1 (You)",
            VadConfig {
                silence_threshold_sec: 1.5,
                min_segment_sec: 3.0,
                max_segment_sec: 10.0,
                energy_threshold: 300.0,
                pre_roll_ms: 300,
                sample_rate: 16_000,
            },
        );

        let sil = silence_frame(0.03, 16_000);
        let speech = sine_frame(0.03, 16_000, 10_000.0);
        let mut t = 1.0;

        // Pre-roll quiet lead-in (0.3s)
        for _ in 0..10 {
            assert!(vad.process_frame(&sil, t).is_none());
            t += 0.03;
        }

        // 4 seconds of active speech
        for _ in 0..133 {
            assert!(vad.process_frame(&speech, t).is_none());
            t += 0.03;
        }

        // 1.65 seconds of pause -> should trigger emission
        let mut emitted = None;
        for _ in 0..60 {
            if let Some(seg) = vad.process_frame(&sil, t) {
                emitted = Some(seg);
                break;
            }
            t += 0.03;
        }

        let seg = emitted.expect("segment emitted after natural pause");
        assert_eq!(seg.speaker_label, "Speaker 1 (You)");
        assert_eq!(seg.channel, ChannelOrigin::LocalMic);
        assert!(seg.sample_duration() >= 4.0);
        // Start time should include pre-roll (~1.0s rather than 1.39s)
        assert!(seg.start_time < 1.30);
    }

    #[test]
    fn continuous_speech_cuts_at_max_segment_limit() {
        let mut vad = AdaptiveVADSegmenter::new(
            ChannelOrigin::RemoteSystem,
            "Speaker 2 (Remote)",
            VadConfig {
                min_segment_sec: 2.0,
                max_segment_sec: 4.0,
                pre_roll_ms: 0,
                ..VadConfig::default()
            },
        );
        let speech = sine_frame(0.05, 16_000, 9000.0);
        let mut t = 0.05;
        let mut emitted = None;
        for _ in 0..100 {
            if let Some(seg) = vad.process_frame(&speech, t) {
                emitted = Some(seg);
                break;
            }
            t += 0.05;
        }
        let seg = emitted.expect("hard max cut should emit");
        assert!(seg.sample_duration() >= 3.9);
    }

    #[test]
    fn flush_emits_pending_audio_on_stop() {
        let mut vad = AdaptiveVADSegmenter::new(
            ChannelOrigin::LocalMic,
            "Speaker 1 (You)",
            VadConfig::default(),
        );
        let speech = sine_frame(0.03, 16_000, 10_000.0);
        let mut t = 0.03;
        for _ in 0..75 {
            let _ = vad.process_frame(&speech, t);
            t += 0.03;
        }
        let flushed = vad.flush(t).expect("flush emits >= 1s speech");
        assert!(flushed.sample_duration() >= 2.0);
    }
}

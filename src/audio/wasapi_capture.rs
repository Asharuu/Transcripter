//! WASAPI Audio Capture Engine: Independent dual-channel background capture threads
//! for Windows System Audio (WASAPI Loopback) and Physical Microphone.

use crossbeam_channel::Sender;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::audio::synchronizer::{
    TARGET_SAMPLE_RATE, calculate_rms_normalized, generate_silence, pcm_f32_to_16k_mono,
    pcm_i16_to_16k_mono,
};
use crate::core::speaker_manager::ChannelOrigin;

/// Normalized 16kHz 16-bit mono audio frame emitted by a capture thread.
#[derive(Debug, Clone)]
pub struct AudioChunk {
    pub channel: ChannelOrigin,
    pub samples: Vec<i16>,
    pub timestamp: f64,
    pub rms: f32,
}

fn unix_timestamp_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub struct AudioEngine {
    stop_flag: Arc<AtomicBool>,
    pause_flag: Arc<AtomicBool>,
    system_thread: Option<JoinHandle<()>>,
    mic_thread: Option<JoinHandle<()>>,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    pub fn new() -> Self {
        Self {
            stop_flag: Arc::new(AtomicBool::new(false)),
            pause_flag: Arc::new(AtomicBool::new(false)),
            system_thread: None,
            mic_thread: None,
        }
    }

    /// Start independent WASAPI Loopback (System) and/or Microphone background threads.
    pub fn start(
        &mut self,
        system_enabled: bool,
        system_device_id: Option<String>,
        mic_enabled: bool,
        mic_device_id: Option<String>,
        chunk_tx: Sender<AudioChunk>,
        error_tx: Sender<String>,
    ) -> Result<(), String> {
        self.stop();

        if !system_enabled && !mic_enabled {
            return Err("Select at least System Audio or Microphone before recording.".to_string());
        }

        self.stop_flag.store(false, Ordering::SeqCst);
        self.pause_flag.store(false, Ordering::SeqCst);

        if system_enabled {
            let stop = Arc::clone(&self.stop_flag);
            let pause = Arc::clone(&self.pause_flag);
            let tx = chunk_tx.clone();
            let err_tx = error_tx.clone();
            self.system_thread = Some(
                thread::Builder::new()
                    .name("wasapi-loopback".to_string())
                    .spawn(move || {
                        if let Err(e) = capture_worker(
                            ChannelOrigin::RemoteSystem,
                            system_device_id.as_deref(),
                            stop,
                            pause,
                            tx,
                        ) {
                            let _ = err_tx.send(format!("System Audio capture error: {e}"));
                        }
                    })
                    .map_err(|e| format!("Failed to spawn system audio thread: {e}"))?,
            );
        }

        if mic_enabled {
            let stop = Arc::clone(&self.stop_flag);
            let pause = Arc::clone(&self.pause_flag);
            let tx = chunk_tx;
            let err_tx = error_tx;
            self.mic_thread = Some(
                thread::Builder::new()
                    .name("wasapi-mic".to_string())
                    .spawn(move || {
                        if let Err(e) = capture_worker(
                            ChannelOrigin::LocalMic,
                            mic_device_id.as_deref(),
                            stop,
                            pause,
                            tx,
                        ) {
                            let _ = err_tx.send(format!("Microphone capture error: {e}"));
                        }
                    })
                    .map_err(|e| format!("Failed to spawn mic thread: {e}"))?,
            );
        }

        Ok(())
    }

    pub fn pause(&self) {
        self.pause_flag.store(true, Ordering::SeqCst);
    }

    pub fn resume(&self) {
        self.pause_flag.store(false, Ordering::SeqCst);
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.pause_flag.store(false, Ordering::SeqCst);
        if let Some(handle) = self.system_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.mic_thread.take() {
            let _ = handle.join();
        }
    }

    pub fn is_running(&self) -> bool {
        (self.system_thread.is_some() || self.mic_thread.is_some())
            && !self.stop_flag.load(Ordering::SeqCst)
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
fn find_wasapi_device(
    direction: wasapi::Direction,
    wanted_id_or_name: Option<&str>,
) -> Result<wasapi::Device, String> {
    use wasapi::{DeviceCollection, get_default_device};

    if let Some(wanted) = wanted_id_or_name {
        if !wanted.trim().is_empty() {
            if let Ok(collection) = DeviceCollection::new(&direction) {
                for dev in (&collection).into_iter().flatten() {
                    let id_match = dev.get_id().ok().as_deref() == Some(wanted);
                    let name_match = dev.get_friendlyname().ok().as_deref() == Some(wanted);
                    if id_match || name_match {
                        return Ok(dev);
                    }
                }
            }
        }
    }

    get_default_device(&direction)
        .map_err(|e| format!("No active WASAPI {direction} audio device found: {e}"))
}

#[cfg(windows)]
fn capture_worker(
    channel: ChannelOrigin,
    device_id_or_name: Option<&str>,
    stop_flag: Arc<AtomicBool>,
    pause_flag: Arc<AtomicBool>,
    tx: Sender<AudioChunk>,
) -> Result<(), String> {
    use std::collections::VecDeque;
    use std::time::Duration;
    use wasapi::{Direction, SampleType, ShareMode, WaveFormat, initialize_mta};

    let _ = initialize_mta();

    // Render device opened with Direction::Capture enables WASAPI Loopback!
    let device_dir = match channel {
        ChannelOrigin::RemoteSystem => Direction::Render,
        ChannelOrigin::LocalMic => Direction::Capture,
    };

    let device = find_wasapi_device(device_dir, device_id_or_name)?;
    let mut audio_client = device
        .get_iaudioclient()
        .map_err(|e| format!("Failed to activate IAudioClient: {e}"))?;

    // Prefer native WASAPI autoconversion straight to 16kHz 16-bit mono PCM;
    // if a driver declines autoconvert, fall back cleanly to the device mix format and resample in Rust.
    let desired_16k = WaveFormat::new(16, 16, &SampleType::Int, TARGET_SAMPLE_RATE as usize, 1, None);
    let (_def_period, min_period) = audio_client.get_periods().unwrap_or((100_000, 30_000));

    let (active_format, is_native_16k_i16) = if audio_client
        .initialize_client(
            &desired_16k,
            min_period,
            &Direction::Capture,
            &ShareMode::Shared,
            true,
        )
        .is_ok()
    {
        (desired_16k, true)
    } else {
        // Re-activate client cleanly for mix-format fallback
        audio_client = device
            .get_iaudioclient()
            .map_err(|e| format!("Failed to re-activate IAudioClient: {e}"))?;
        let mix_fmt = audio_client
            .get_mixformat()
            .map_err(|e| format!("Failed to query device mix format: {e}"))?;
        audio_client
            .initialize_client(
                &mix_fmt,
                min_period,
                &Direction::Capture,
                &ShareMode::Shared,
                false,
            )
            .map_err(|e| format!("Failed to initialize WASAPI client: {e}"))?;
        (mix_fmt, false)
    };

    let h_event = audio_client
        .set_get_eventhandle()
        .map_err(|e| format!("Failed to register WASAPI event handle: {e}"))?;

    let capture_client = audio_client
        .get_audiocaptureclient()
        .map_err(|e| format!("Failed to obtain IAudioCaptureClient: {e}"))?;

    let block_align = active_format.get_blockalign() as usize;
    let src_rate = active_format.get_samplespersec();
    let src_channels = active_format.get_nchannels();
    let src_bits = active_format.get_bitspersample();
    let src_is_float = matches!(active_format.get_subformat(), Ok(SampleType::Float));

    // Target 30ms chunk cadence for low-latency VU meter and VAD responsiveness
    let chunk_frames = ((src_rate as usize) * 30 / 1000).max(160);
    let chunk_bytes = chunk_frames * block_align.max(2);
    let mut byte_queue: VecDeque<u8> = VecDeque::with_capacity(chunk_bytes * 8);

    audio_client
        .start_stream()
        .map_err(|e| format!("Failed to start WASAPI capture stream: {e}"))?;

    while !stop_flag.load(Ordering::Relaxed) {
        if pause_flag.load(Ordering::Relaxed) {
            byte_queue.clear();
            thread::sleep(Duration::from_millis(30));
            continue;
        }

        // Wait up to 30ms for audio packet notification; timeout is NORMAL when system audio is silent.
        let signaled = h_event.wait_for_event(30).is_ok();

        let prev_len = byte_queue.len();
        let _ = capture_client.read_from_device_to_deque(&mut byte_queue);

        if byte_queue.len() >= chunk_bytes {
            while byte_queue.len() >= chunk_bytes {
                let raw: Vec<u8> = byte_queue.drain(..chunk_bytes).collect();
                let samples = if is_native_16k_i16 {
                    bytes_to_i16_le(&raw)
                } else {
                    convert_raw_to_16k_mono(&raw, src_rate, src_channels, src_bits, src_is_float)
                };
                if !samples.is_empty() {
                    let rms = calculate_rms_normalized(&samples);
                    let _ = tx.send(AudioChunk {
                        channel,
                        samples,
                        timestamp: unix_timestamp_now(),
                        rms,
                    });
                }
            }
        } else if !signaled && byte_queue.len() == prev_len {
            // Loopback / silent heartbeat: keep VAD silence timers advancing smoothly
            let silence = generate_silence(TARGET_SAMPLE_RATE, 0.03);
            let _ = tx.send(AudioChunk {
                channel,
                samples: silence,
                timestamp: unix_timestamp_now(),
                rms: 0.0,
            });
        }
    }

    let _ = audio_client.stop_stream();
    Ok(())
}

#[cfg(not(windows))]
fn capture_worker(
    _channel: ChannelOrigin,
    _device_id_or_name: Option<&str>,
    _stop_flag: Arc<AtomicBool>,
    _pause_flag: Arc<AtomicBool>,
    _tx: Sender<AudioChunk>,
) -> Result<(), String> {
    Err("WASAPI audio capture is only supported on Windows.".to_string())
}

fn bytes_to_i16_le(raw: &[u8]) -> Vec<i16> {
    raw.chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]))
        .collect()
}

fn convert_raw_to_16k_mono(
    raw: &[u8],
    src_rate: u32,
    src_channels: u16,
    src_bits: u16,
    src_is_float: bool,
) -> Vec<i16> {
    if src_is_float && src_bits == 32 {
        let floats: Vec<f32> = raw
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        pcm_f32_to_16k_mono(&floats, src_rate, src_channels)
    } else if src_bits == 16 {
        let ints = bytes_to_i16_le(raw);
        pcm_i16_to_16k_mono(&ints, src_rate, src_channels)
    } else if src_bits == 32 {
        let floats: Vec<f32> = raw
            .chunks_exact(4)
            .map(|c| (i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32) / (i32::MAX as f32))
            .collect();
        pcm_f32_to_16k_mono(&floats, src_rate, src_channels)
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_32bit_float_stereo_48k_to_16k_mono() {
        let mut raw = Vec::with_capacity(480 * 2 * 4);
        for _ in 0..480 {
            raw.extend_from_slice(&0.25f32.to_le_bytes());
            raw.extend_from_slice(&0.25f32.to_le_bytes());
        }
        let out = convert_raw_to_16k_mono(&raw, 48_000, 2, 32, true);
        assert_eq!(out.len(), 160);
        assert!((out[10] as i32 - 8191).abs() <= 2);
    }

    #[test]
    fn converts_16bit_le_bytes_accurately() {
        let samples = [0i16, 1000, -1000, 32767, -32768];
        let raw: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        assert_eq!(bytes_to_i16_le(&raw), samples);
    }

    #[cfg(windows)]
    #[test]
    fn wasapi_loopback_and_mic_engine_start_stop_smoke() {
        use crate::audio::device_manager::{list_loopback_devices, list_microphone_devices};
        use crossbeam_channel::unbounded;
        use std::time::Duration;

        let loopbacks = list_loopback_devices();
        let mics = list_microphone_devices();
        println!("Detected {} loopback, {} mic devices", loopbacks.len(), mics.len());
        if loopbacks.is_empty() && mics.is_empty() {
            return;
        }

        let (tx, rx) = unbounded();
        let (err_tx, err_rx) = unbounded();
        let mut engine = AudioEngine::new();
        engine
            .start(!loopbacks.is_empty(), None, !mics.is_empty(), None, tx, err_tx)
            .expect("AudioEngine::start");

        thread::sleep(Duration::from_millis(200));
        engine.stop();

        let errs: Vec<String> = err_rx.try_iter().collect();
        let chunks: Vec<AudioChunk> = rx.try_iter().collect();
        println!("Received {} chunks, errors: {:?}", chunks.len(), errs);
        assert!(errs.is_empty(), "WASAPI capture errors: {:?}", errs);
        assert!(!chunks.is_empty(), "Expected audio or silence heartbeat chunks");
    }
}

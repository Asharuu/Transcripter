//! Main `eframe`/`egui` Application Dashboard for Transcripter.

use chrono::Local;
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Align, Color32, CornerRadius, FontId, Layout, RichText, Stroke, Vec2};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::audio::device_manager::{
    AudioDeviceInfo, list_loopback_devices, list_microphone_devices,
};
use crate::audio::meeting_detector::{DetectedMeeting, MeetingDetector};
use crate::audio::synchronizer::{StreamSynchronizer, SyncedTranscriptItem};
use crate::audio::vad_segmenter::{AdaptiveVADSegmenter, SpeechSegment, VadConfig};
use crate::audio::wasapi_capture::{AudioChunk, AudioEngine};
use crate::core::config::{AVAILABLE_MODELS, AppConfig, LanguageMode};
use crate::core::credentials::CredentialManager;
use crate::core::session_manager::{SessionManager, SessionMetadata, format_relative_time};
use crate::core::speaker_manager::{ChannelOrigin, SpeakerTurnManager};
use crate::core::startup_manager::{create_shortcut, is_startup_enabled, set_startup_enabled};
use crate::stt::gemini_stt::GeminiSTTEngine;
use crate::stt::post_processor::ConservativePostProcessor;
use crate::ui::theme::{
    AMBER_BRIGHT, AMBER_DARK, BG_CANVAS, BG_SELECTED, BG_SIDEBAR, BG_SURFACE,
    BORDER_CONTROL, BORDER_SUBTLE, CRIMSON, CRIMSON_BG, CRIMSON_BRIGHT, EMERALD, EMERALD_BRIGHT,
    EMERALD_DARK, SPEAKER_SWATCHES, TEXT_BRIGHT, TEXT_DIM, TEXT_MUTED, TEXT_PRIMARY,
    apply_phosphor_theme,
};
use crate::ui::tray::{SystemTrayController, TrayCommand};

enum AppEvent {
    LevelUpdate { channel: ChannelOrigin, rms: f32 },
    TranscribedSegment(SyncedTranscriptItem),
    StatusMessage(String),
    ErrorMessage(String),
    MeetingDetected(DetectedMeeting),
    ConnectionTestResult(Result<String, String>),
}

struct ActiveMeetingAlert {
    meeting: DetectedMeeting,
    remaining_secs: f32,
    total_secs: f32,
    last_tick: Instant,
    hovered: bool,
}

struct SettingsDraft {
    api_key_input: String,
    show_api_key: bool,
    testing_connection: bool,
    test_result: Option<Result<String, String>>,
    system_device_id: Option<String>,
    mic_device_id: Option<String>,
    stt_model: String,
    language_mode: LanguageMode,
    ai_post_processing: bool,
    auto_detect_meetings: bool,
    vad_silence_sec: f64,
    min_segment_sec: f64,
    max_segment_sec: f64,
    energy_threshold: f32,
    pre_roll_ms: u32,
    speaker_turn_timeout: f64,
    launch_at_startup: bool,
    start_minimized: bool,
    minimize_to_tray_on_close: bool,
    shortcut_status: Option<Result<String, String>>,
}

struct PipelineRuntime {
    chunk_tx: Sender<AudioChunk>,
    flush_tx: Sender<f64>,
    _worker: thread::JoinHandle<()>,
}

pub struct TranscripterApp {
    config: AppConfig,
    session_manager: SessionManager,
    turn_manager: SpeakerTurnManager,
    synchronizer: StreamSynchronizer,
    audio_engine: AudioEngine,
    pipeline: Option<PipelineRuntime>,

    // Audio devices cache
    loopback_devices: Vec<AudioDeviceInfo>,
    mic_devices: Vec<AudioDeviceInfo>,

    // Recording & Session state
    is_recording: bool,
    is_paused: bool,
    session_title: String,
    active_session_id: Option<String>,
    session_start_unix: f64,
    session_accumulated_sec: f64,
    session_duration_sec: f64,

    // Independent live RMS meters (0.0 ..= 1.0)
    system_rms: f32,
    mic_rms: f32,

    // Sidebar & History UI state
    sidebar_open: bool,
    sessions: Vec<SessionMetadata>,
    session_search: String,
    renaming_session: Option<(String, String)>,
    pending_delete_session: Option<SessionMetadata>,

    // Transcript UI state
    transcript_search: String,
    scroll_to_bottom: bool,
    status_text: String,
    has_api_key: bool,

    // Modals
    settings_open: bool,
    settings_draft: Option<SettingsDraft>,
    speakers_modal_open: bool,
    speaker_rename_drafts: HashMap<String, String>,

    // Meeting detector background state
    meeting_detector: Arc<Mutex<MeetingDetector>>,
    meeting_stop: Arc<AtomicBool>,
    meeting_alert: Option<ActiveMeetingAlert>,

    // Cross-thread event channel & System Tray
    event_tx: Sender<AppEvent>,
    event_rx: Receiver<AppEvent>,
    tray: Option<SystemTrayController>,
    force_quit: bool,
    start_hidden_applied: bool,
    start_minimized_arg: bool,
}

impl TranscripterApp {
    pub fn new(cc: &eframe::CreationContext<'_>, start_minimized_arg: bool) -> Self {
        apply_phosphor_theme(&cc.egui_ctx);

        let config = AppConfig::load_default();
        let session_manager = SessionManager::new();
        let sessions = session_manager.list_sessions();

        let mut turn_manager = SpeakerTurnManager::new(config.audio.speaker_turn_timeout);
        turn_manager.speaker_colors = config.speaker_colors.clone();

        let loopback_devices = list_loopback_devices();
        let mic_devices = list_microphone_devices();
        let has_api_key = CredentialManager::has_api_key();

        let (event_tx, event_rx) = unbounded();

        // System tray (non-fatal if platform restricts tray)
        let tray = SystemTrayController::new(cc.egui_ctx.clone()).ok();

        // Background meeting detector thread
        let mut detector = MeetingDetector::new();
        detector.set_enabled(config.auto_detect_meetings);
        let meeting_detector = Arc::new(Mutex::new(detector));
        let meeting_stop = Arc::new(AtomicBool::new(false));
        {
            let det = Arc::clone(&meeting_detector);
            let stop = Arc::clone(&meeting_stop);
            let tx = event_tx.clone();
            let ctx = cc.egui_ctx.clone();
            let _ = thread::Builder::new()
                .name("meeting-detector".to_string())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        thread::sleep(Duration::from_secs(2));
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        let newly = {
                            if let Ok(mut guard) = det.lock() {
                                guard.scan_system()
                            } else {
                                Vec::new()
                            }
                        };
                        for m in newly {
                            let _ = tx.send(AppEvent::MeetingDetected(m));
                            ctx.request_repaint();
                        }
                    }
                });
        }

        let status_text = if has_api_key {
            "Ready — press START to capture System Audio & Microphone".to_string()
        } else {
            "Gemini API key not configured. Open Settings to enter your key.".to_string()
        };

        Self {
            config,
            session_manager,
            turn_manager,
            synchronizer: StreamSynchronizer::new(),
            audio_engine: AudioEngine::new(),
            pipeline: None,
            loopback_devices,
            mic_devices,
            is_recording: false,
            is_paused: false,
            session_title: "Untitled Session".to_string(),
            active_session_id: None,
            session_start_unix: 0.0,
            session_accumulated_sec: 0.0,
            session_duration_sec: 0.0,
            system_rms: 0.0,
            mic_rms: 0.0,
            sidebar_open: true,
            sessions,
            session_search: String::new(),
            renaming_session: None,
            pending_delete_session: None,
            transcript_search: String::new(),
            scroll_to_bottom: false,
            status_text,
            has_api_key,
            settings_open: false,
            settings_draft: None,
            speakers_modal_open: false,
            speaker_rename_drafts: HashMap::new(),
            meeting_detector,
            meeting_stop,
            meeting_alert: None,
            event_tx,
            event_rx,
            tray,
            force_quit: false,
            start_hidden_applied: false,
            start_minimized_arg,
        }
    }

    fn current_unix() -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }

    fn current_elapsed_seconds(&self) -> f64 {
        if self.is_recording && self.session_start_unix > 0.0 {
            self.session_accumulated_sec + (Self::current_unix() - self.session_start_unix).max(0.0)
        } else if self.session_duration_sec > 0.0 {
            self.session_duration_sec
        } else {
            self.session_accumulated_sec
        }
    }

    fn refresh_devices(&mut self) {
        self.loopback_devices = list_loopback_devices();
        self.mic_devices = list_microphone_devices();
        self.status_text = format!(
            "Refreshed audio endpoints: {} loopback, {} mic",
            self.loopback_devices.len(),
            self.mic_devices.len()
        );
    }

    fn spawn_pipeline(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let (chunk_tx, chunk_rx) = unbounded::<AudioChunk>();
        let (flush_tx, flush_rx) = unbounded::<f64>();
        let (err_tx, err_rx) = unbounded::<String>();

        // Forward audio capture errors into UI event bus
        {
            let ui_tx = self.event_tx.clone();
            let ui_ctx = ctx.clone();
            let _ = thread::Builder::new()
                .name("audio-err-fwd".to_string())
                .spawn(move || {
                    while let Ok(err) = err_rx.recv() {
                        let _ = ui_tx.send(AppEvent::ErrorMessage(err));
                        ui_ctx.request_repaint();
                    }
                });
        }

        self.audio_engine.start(
            self.config.system_audio_enabled,
            self.config.system_audio_device_id.clone(),
            self.config.microphone_enabled,
            self.config.microphone_device_id.clone(),
            chunk_tx.clone(),
            err_tx,
        )?;

        let vad_cfg = VadConfig {
            sample_rate: self.config.audio.sample_rate,
            silence_threshold_sec: self.config.audio.vad_silence_seconds,
            min_segment_sec: self.config.audio.min_segment_seconds,
            max_segment_sec: self.config.audio.max_segment_seconds,
            energy_threshold: self.config.audio.energy_threshold,
            pre_roll_ms: self.config.audio.pre_roll_ms,
        };
        let local_label = self.config.local_speaker_name.clone();
        let remote_label = self.config.remote_speaker_name.clone();
        let stt_model = self.config.stt_model.clone();
        let lang_mode = self.config.language_mode;
        let post_process_enabled = self.config.ai_post_processing_enabled;
        let base_start_unix = self.session_start_unix;
        let base_accumulated = self.session_accumulated_sec;
        let ui_tx = self.event_tx.clone();
        let ui_ctx = ctx.clone();

        let worker = thread::Builder::new()
            .name("vad-stt-pipeline".to_string())
            .spawn(move || {
                let mut mic_vad =
                    AdaptiveVADSegmenter::new(ChannelOrigin::LocalMic, local_label, vad_cfg.clone());
                let mut sys_vad =
                    AdaptiveVADSegmenter::new(ChannelOrigin::RemoteSystem, remote_label, vad_cfg);

                let dispatch_segment = |segment: SpeechSegment,
                                        model: &str,
                                        lang: LanguageMode,
                                        do_post: bool,
                                        tx: Sender<AppEvent>,
                                        ctx_clone: egui::Context| {
                    let model = model.to_string();
                    let _ = thread::Builder::new()
                        .name("gemini-stt-job".to_string())
                        .spawn(move || {
                            let _ = tx.send(AppEvent::StatusMessage(format!(
                                "Transcribing {} ({:.1}s)...",
                                segment.speaker_label,
                                segment.sample_duration()
                            )));
                            ctx_clone.request_repaint();

                            let stt = GeminiSTTEngine::new(&model, lang);
                            let raw_text = stt.transcribe(&segment.pcm_samples, segment.sample_rate);
                            if raw_text.trim().is_empty() {
                                let _ = tx.send(AppEvent::StatusMessage(
                                    "Listening & buffering speech...".to_string(),
                                ));
                                ctx_clone.request_repaint();
                                return;
                            }

                            let final_text = if do_post {
                                let post = ConservativePostProcessor::new(&model);
                                post.process(&raw_text)
                            } else {
                                raw_text
                            };

                            let rel_start =
                                base_accumulated + (segment.start_time - base_start_unix).max(0.0);
                            let rel_end = rel_start + segment.duration();

                            let _ = tx.send(AppEvent::TranscribedSegment(SyncedTranscriptItem {
                                channel: segment.channel,
                                speaker: segment.speaker_label,
                                text: final_text,
                                start_time: rel_start,
                                end_time: rel_end,
                            }));
                            let _ = tx.send(AppEvent::StatusMessage(
                                "Listening & buffering speech...".to_string(),
                            ));
                            ctx_clone.request_repaint();
                        });
                };

                loop {
                    crossbeam_channel::select! {
                        recv(chunk_rx) -> msg => {
                            let Ok(chunk) = msg else { break; };
                            let _ = ui_tx.send(AppEvent::LevelUpdate {
                                channel: chunk.channel,
                                rms: chunk.rms,
                            });
                            let seg = match chunk.channel {
                                ChannelOrigin::LocalMic => mic_vad.process_frame(&chunk.samples, chunk.timestamp),
                                ChannelOrigin::RemoteSystem => sys_vad.process_frame(&chunk.samples, chunk.timestamp),
                            };
                            if let Some(s) = seg {
                                dispatch_segment(s, &stt_model, lang_mode, post_process_enabled, ui_tx.clone(), ui_ctx.clone());
                            }
                        }
                        recv(flush_rx) -> msg => {
                            let Ok(now) = msg else { break; };
                            if let Some(s) = mic_vad.flush(now) {
                                dispatch_segment(s, &stt_model, lang_mode, post_process_enabled, ui_tx.clone(), ui_ctx.clone());
                            }
                            if let Some(s) = sys_vad.flush(now) {
                                dispatch_segment(s, &stt_model, lang_mode, post_process_enabled, ui_tx.clone(), ui_ctx.clone());
                            }
                            break;
                        }
                    }
                }
            })
            .map_err(|e| format!("Failed to start VAD pipeline thread: {e}"))?;

        self.pipeline = Some(PipelineRuntime {
            chunk_tx,
            flush_tx,
            _worker: worker,
        });
        Ok(())
    }

    fn stop_pipeline(&mut self, flush_buffers: bool) {
        self.audio_engine.stop();
        if let Some(pipe) = self.pipeline.take() {
            if flush_buffers {
                let _ = pipe.flush_tx.send(Self::current_unix());
            }
            drop(pipe.chunk_tx);
            drop(pipe.flush_tx);
        }
        self.system_rms = 0.0;
        self.mic_rms = 0.0;
    }

    fn toggle_recording(&mut self, ctx: &egui::Context) {
        if !self.is_recording && !self.is_paused {
            self.start_recording(ctx);
        } else if self.is_recording {
            self.pause_recording();
        } else {
            self.resume_recording(ctx);
        }
    }

    fn start_recording(&mut self, ctx: &egui::Context) {
        self.has_api_key = CredentialManager::has_api_key();
        if !self.has_api_key {
            self.status_text =
                "API key missing — configure your Gemini API key in Settings first.".to_string();
            self.open_settings();
            return;
        }
        if !self.config.system_audio_enabled && !self.config.microphone_enabled {
            self.status_text = "Select at least System Audio or Microphone first.".to_string();
            return;
        }

        self.session_accumulated_sec = 0.0;
        self.session_duration_sec = 0.0;
        self.session_start_unix = Self::current_unix();

        if let Err(err) = self.spawn_pipeline(ctx) {
            self.status_text = format!("Audio start failed: {err}");
            return;
        }

        self.is_recording = true;
        self.is_paused = false;
        self.set_detector_recording(true);
        if let Some(tray) = &self.tray {
            tray.update_recording_state(true, false);
        }
        self.status_text = "Listening & buffering speech...".to_string();
    }

    fn pause_recording(&mut self) {
        if !self.is_recording {
            return;
        }
        let now = Self::current_unix();
        if self.session_start_unix > 0.0 {
            self.session_accumulated_sec += (now - self.session_start_unix).max(0.0);
            self.session_duration_sec = self.session_accumulated_sec;
        }

        self.is_recording = false;
        self.is_paused = true;
        self.stop_pipeline(true);
        self.turn_manager.finalize_active_turn();
        self.save_current_session();

        if let Some(tray) = &self.tray {
            tray.update_recording_state(false, true);
        }
        self.status_text = "Session paused. Press RESUME to continue or END to save & reset.".to_string();
    }

    fn resume_recording(&mut self, ctx: &egui::Context) {
        if self.is_recording {
            return;
        }
        self.session_start_unix = Self::current_unix();
        if let Err(err) = self.spawn_pipeline(ctx) {
            self.status_text = format!("Audio resume failed: {err}");
            return;
        }

        self.is_recording = true;
        self.is_paused = false;
        self.set_detector_recording(true);
        if let Some(tray) = &self.tray {
            tray.update_recording_state(true, false);
        }
        self.status_text = "Recording resumed. Listening & buffering speech...".to_string();
    }

    fn end_session(&mut self) {
        let had_content = self.is_recording || self.is_paused || !self.turn_manager.turns.is_empty();
        if self.is_recording {
            let now = Self::current_unix();
            if self.session_start_unix > 0.0 {
                self.session_accumulated_sec += (now - self.session_start_unix).max(0.0);
                self.session_duration_sec = self.session_accumulated_sec;
            }
            self.stop_pipeline(true);
        } else {
            self.stop_pipeline(false);
        }

        self.is_recording = false;
        self.is_paused = false;
        self.set_detector_recording(false);
        if let Some(tray) = &self.tray {
            tray.update_recording_state(false, false);
        }

        self.turn_manager.finalize_active_turn();
        let saved_title = self.session_title.trim().to_string();
        if !self.turn_manager.turns.is_empty() {
            self.save_current_session();
        }

        self.prepare_new_session(if had_content { Some(saved_title) } else { None });
    }

    fn prepare_new_session(&mut self, saved_title: Option<String>) {
        self.is_recording = false;
        self.is_paused = false;
        self.set_detector_recording(false);
        self.session_start_unix = 0.0;
        self.session_accumulated_sec = 0.0;
        self.session_duration_sec = 0.0;
        self.active_session_id = None;
        self.system_rms = 0.0;
        self.mic_rms = 0.0;

        self.turn_manager.reset();
        self.session_title = "Untitled Session".to_string();
        self.transcript_search.clear();

        if let Some(title) = saved_title {
            let label = if title.is_empty() { "Untitled Session" } else { &title };
            self.status_text = format!("Session '{label}' saved. New session ready.");
        } else {
            self.status_text = "New session ready. Press START to listen.".to_string();
        }
    }

    fn set_detector_recording(&self, active: bool) {
        if let Ok(mut det) = self.meeting_detector.lock() {
            det.set_recording_active(active);
        }
    }

    fn save_current_session(&mut self) {
        if self.turn_manager.turns.is_empty() {
            return;
        }
        let duration = self.current_elapsed_seconds();
        let title = {
            let t = self.session_title.trim();
            if t.is_empty() { "Untitled Session" } else { t }
        };
        let dt = Local::now();
        let md = self.turn_manager.to_markdown(title, dt, duration);
        let txt = self.turn_manager.to_plain_text(title, dt, duration);

        match self.session_manager.save_or_update_session(
            self.active_session_id.as_deref(),
            title,
            duration,
            self.config.system_audio_enabled,
            self.config.microphone_enabled,
            &md,
            &txt,
        ) {
            Ok(meta) => {
                self.active_session_id = Some(meta.id);
                self.sessions = self.session_manager.list_sessions();
            }
            Err(e) => {
                self.status_text = format!("Save error: {e}");
            }
        }
    }

    fn load_session(&mut self, meta: &SessionMetadata) {
        if self.is_recording || self.is_paused {
            self.end_session();
        }
        let Some(md_path) = &meta.markdown_file else {
            self.status_text = "No markdown transcript file for this session.".to_string();
            return;
        };
        match fs::read_to_string(md_path) {
            Ok(content) => {
                self.active_session_id = Some(meta.id.clone());
                self.session_title = meta.title.clone();
                self.session_duration_sec = meta.duration_seconds;
                self.session_accumulated_sec = meta.duration_seconds;
                self.turn_manager.load_from_markdown(&content);
                self.status_text = format!(
                    "Loaded '{}' ({} turns)",
                    meta.title,
                    self.turn_manager.turns.len()
                );
            }
            Err(e) => {
                self.status_text = format!("Failed to read session file: {e}");
            }
        }
    }

    fn export_current(&mut self, as_markdown: bool) {
        let title = {
            let t = self.session_title.trim();
            if t.is_empty() { "Transcript" } else { t }
        };
        let duration = self.current_elapsed_seconds();
        let dt = Local::now();
        let (ext, filter_name, content) = if as_markdown {
            ("md", "Markdown", self.turn_manager.to_markdown(title, dt, duration))
        } else {
            ("txt", "Plain Text", self.turn_manager.to_plain_text(title, dt, duration))
        };

        let safe_default = format!("{title}.{ext}");
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(&safe_default)
            .add_filter(filter_name, &[ext])
            .save_file()
        {
            match fs::write(&path, content) {
                Ok(_) => {
                    self.status_text = format!("Exported to {}", path.display());
                }
                Err(e) => {
                    self.status_text = format!("Export failed: {e}");
                }
            }
        }
    }

    fn copy_to_clipboard(&mut self, text: &str, label: &str) {
        match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.to_string())) {
            Ok(_) => self.status_text = format!("{label} copied to clipboard."),
            Err(e) => self.status_text = format!("Clipboard error: {e}"),
        }
    }

    fn open_settings(&mut self) {
        let existing_key = CredentialManager::get_api_key().unwrap_or_default();
        self.settings_draft = Some(SettingsDraft {
            api_key_input: existing_key,
            show_api_key: false,
            testing_connection: false,
            test_result: None,
            system_device_id: self.config.system_audio_device_id.clone(),
            mic_device_id: self.config.microphone_device_id.clone(),
            stt_model: self.config.stt_model.clone(),
            language_mode: self.config.language_mode,
            ai_post_processing: self.config.ai_post_processing_enabled,
            auto_detect_meetings: self.config.auto_detect_meetings,
            vad_silence_sec: self.config.audio.vad_silence_seconds,
            min_segment_sec: self.config.audio.min_segment_seconds,
            max_segment_sec: self.config.audio.max_segment_seconds,
            energy_threshold: self.config.audio.energy_threshold,
            pre_roll_ms: self.config.audio.pre_roll_ms,
            speaker_turn_timeout: self.config.audio.speaker_turn_timeout,
            launch_at_startup: is_startup_enabled(),
            start_minimized: self.config.start_minimized_to_tray,
            minimize_to_tray_on_close: self.config.minimize_to_tray_on_close,
            shortcut_status: None,
        });
        self.settings_open = true;
    }

    fn open_speakers_modal(&mut self) {
        self.speaker_rename_drafts.clear();
        for (name, _) in self.turn_manager.unique_speakers() {
            self.speaker_rename_drafts.insert(name.clone(), name);
        }
        self.speakers_modal_open = true;
    }

    fn process_background_events(&mut self, ctx: &egui::Context) {
        // Process system tray commands
        let tray_cmds: Vec<TrayCommand> = self
            .tray
            .as_ref()
            .map(|t| t.rx.try_iter().collect())
            .unwrap_or_default();
        for cmd in tray_cmds {
            match cmd {
                TrayCommand::ShowWindow => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                TrayCommand::ToggleRecording => {
                    self.toggle_recording(ctx);
                }
                TrayCommand::OpenSettings => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    self.open_settings();
                }
                TrayCommand::Quit => {
                    self.force_quit = true;
                    if self.is_recording {
                        self.end_session();
                    }
                    self.meeting_stop.store(true, Ordering::SeqCst);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        // Process audio/STT/meeting events
        let mut received_segments = false;
        while let Ok(ev) = self.event_rx.try_recv() {
            match ev {
                AppEvent::LevelUpdate { channel, rms } => match channel {
                    ChannelOrigin::RemoteSystem => {
                        self.system_rms = (self.system_rms * 0.55 + rms * 0.45).clamp(0.0, 1.0);
                    }
                    ChannelOrigin::LocalMic => {
                        self.mic_rms = (self.mic_rms * 0.55 + rms * 0.45).clamp(0.0, 1.0);
                    }
                },
                AppEvent::TranscribedSegment(item) => {
                    self.synchronizer.push(item);
                    received_segments = true;
                }
                AppEvent::StatusMessage(msg) => {
                    self.status_text = msg;
                }
                AppEvent::ErrorMessage(err) => {
                    self.status_text = err;
                }
                AppEvent::MeetingDetected(meeting) => {
                    if self.config.auto_detect_meetings && !self.is_recording && !self.is_paused {
                        self.meeting_alert = Some(ActiveMeetingAlert {
                            meeting,
                            remaining_secs: 15.0,
                            total_secs: 15.0,
                            last_tick: Instant::now(),
                            hovered: false,
                        });
                        // Bring attention if running in background
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                            egui::UserAttentionType::Informational,
                        ));
                    }
                }
                AppEvent::ConnectionTestResult(res) => {
                    if let Some(draft) = &mut self.settings_draft {
                        draft.testing_connection = false;
                        draft.test_result = Some(res);
                    }
                }
            }
        }

        if received_segments {
            for item in self.synchronizer.drain_ordered() {
                self.turn_manager.add_segment(
                    &item.speaker,
                    item.channel,
                    &item.text,
                    item.start_time,
                    item.end_time,
                );
            }
            self.scroll_to_bottom = true;
            self.save_current_session();
        }
    }

    fn render_sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("sidebar_panel")
            .resizable(true)
            .default_width(250.0)
            .min_width(210.0)
            .max_width(340.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_SIDEBAR)
                    .inner_margin(egui::Margin::same(12))
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE)),
            )
            .show(ctx, |ui| {
                // Header row
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("TRANSCRIPTER // LAB")
                            .monospace()
                            .strong()
                            .size(12.5)
                            .color(EMERALD),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("◧").size(13.0).color(EMERALD_BRIGHT))
                                    .min_size(Vec2::new(26.0, 24.0)),
                            )
                            .on_hover_text("Collapse Sidebar (Ctrl+B)")
                            .clicked()
                        {
                            self.sidebar_open = false;
                        }
                    });
                });

                ui.add_space(10.0);

                // + NEW SESSION primary button
                let new_btn = egui::Button::new(
                    RichText::new("+ NEW SESSION")
                        .monospace()
                        .strong()
                        .size(12.0)
                        .color(Color32::WHITE),
                )
                .fill(EMERALD_DARK)
                .stroke(Stroke::new(1.0_f32, EMERALD_BRIGHT))
                .min_size(Vec2::new(ui.available_width(), 32.0));
                if ui.add(new_btn).clicked() {
                    if self.is_recording || self.is_paused {
                        self.end_session();
                    } else {
                        self.prepare_new_session(None);
                    }
                }

                ui.add_space(12.0);
                ui.label(
                    RichText::new("RECENT SESSIONS")
                        .monospace()
                        .strong()
                        .size(10.5)
                        .color(EMERALD_BRIGHT),
                );
                ui.add_space(4.0);

                // Session search input
                ui.add(
                    egui::TextEdit::singleline(&mut self.session_search)
                        .hint_text("Filter sessions...")
                        .desired_width(f32::INFINITY),
                );

                ui.add_space(6.0);

                // Reserve space for bottom Settings button
                let scroll_height = (ui.available_height() - 44.0).max(80.0);
                let query = self.session_search.trim().to_lowercase();
                let sessions_snapshot = self.sessions.clone();

                let mut clicked_load: Option<SessionMetadata> = None;
                let mut action_rename: Option<SessionMetadata> = None;
                let mut action_delete: Option<SessionMetadata> = None;
                let mut action_copy_md: Option<SessionMetadata> = None;
                let mut action_copy_txt: Option<SessionMetadata> = None;
                let mut action_export_md: Option<SessionMetadata> = None;
                let mut action_export_txt: Option<SessionMetadata> = None;

                egui::ScrollArea::vertical()
                    .id_salt("sessions_scroll")
                    .max_height(scroll_height)
                    .show(ui, |ui| {
                        let mut shown = 0usize;
                        for sess in sessions_snapshot.iter().take(40) {
                            if !query.is_empty() && !sess.title.to_lowercase().contains(&query) {
                                continue;
                            }
                            shown += 1;
                            let is_active =
                                self.active_session_id.as_deref() == Some(sess.id.as_str());
                            let bg = if is_active { BG_SELECTED } else { BG_SURFACE };
                            let stroke_col = if is_active { EMERALD } else { BORDER_SUBTLE };

                            let resp = egui::Frame::new()
                                .fill(bg)
                                .stroke(Stroke::new(1.0_f32, stroke_col))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let rel = format_relative_time(&sess.created_at);
                                        let dur =
                                            SpeakerTurnManager::format_duration(sess.duration_seconds);
                                        let time_tag = if rel.is_empty() { dur.clone() } else { rel };

                                        let title_resp = ui
                                            .add(
                                                egui::Label::new(
                                                    RichText::new(&sess.title)
                                                        .size(12.0)
                                                        .strong()
                                                        .color(TEXT_BRIGHT),
                                                )
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_text(format!(
                                                "{}\nDuration: {}\nCreated: {}",
                                                sess.title, dur, sess.created_at
                                            ));
                                        if title_resp.clicked() {
                                            clicked_load = Some(sess.clone());
                                        }

                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.menu_button(
                                                RichText::new("⋮").strong().color(TEXT_MUTED),
                                                |ui| {
                                                    if ui.button("Rename").clicked() {
                                                        action_rename = Some(sess.clone());
                                                        ui.close_menu();
                                                    }
                                                    if ui.button("Copy Markdown").clicked() {
                                                        action_copy_md = Some(sess.clone());
                                                        ui.close_menu();
                                                    }
                                                    if ui.button("Copy Plain Text").clicked() {
                                                        action_copy_txt = Some(sess.clone());
                                                        ui.close_menu();
                                                    }
                                                    ui.separator();
                                                    if ui.button("Export .md...").clicked() {
                                                        action_export_md = Some(sess.clone());
                                                        ui.close_menu();
                                                    }
                                                    if ui.button("Export .txt...").clicked() {
                                                        action_export_txt = Some(sess.clone());
                                                        ui.close_menu();
                                                    }
                                                    ui.separator();
                                                    if ui
                                                        .button(
                                                            RichText::new("Delete")
                                                                .color(CRIMSON_BRIGHT),
                                                        )
                                                        .clicked()
                                                    {
                                                        action_delete = Some(sess.clone());
                                                        ui.close_menu();
                                                    }
                                                },
                                            );
                                            ui.label(
                                                RichText::new(time_tag)
                                                    .monospace()
                                                    .size(10.0)
                                                    .color(TEXT_DIM),
                                            );
                                        });
                                    });
                                });

                            if resp.response.interact(egui::Sense::click()).clicked() {
                                clicked_load = Some(sess.clone());
                            }
                            ui.add_space(4.0);
                        }

                        if shown == 0 {
                            ui.add_space(16.0);
                            ui.centered_and_justified(|ui| {
                                ui.label(
                                    RichText::new("No saved sessions yet.")
                                        .size(11.5)
                                        .color(TEXT_DIM),
                                );
                            });
                        }
                    });

                if let Some(s) = clicked_load {
                    self.load_session(&s);
                }
                if let Some(s) = action_rename {
                    self.renaming_session = Some((s.id, s.title));
                }
                if let Some(s) = action_delete {
                    self.pending_delete_session = Some(s);
                }
                if let Some(s) = action_copy_md {
                    if let Some(p) = s.markdown_file.as_deref() {
                        if let Ok(txt) = fs::read_to_string(p) {
                            self.copy_to_clipboard(&txt, "Markdown");
                        }
                    }
                }
                if let Some(s) = action_copy_txt {
                    if let Some(p) = s.txt_file.as_deref() {
                        if let Ok(txt) = fs::read_to_string(p) {
                            self.copy_to_clipboard(&txt, "Plain text");
                        }
                    }
                }
                if let Some(s) = action_export_md {
                    self.export_saved_file(&s, true);
                }
                if let Some(s) = action_export_txt {
                    self.export_saved_file(&s, false);
                }

                // Bottom Settings button
                ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                    let settings_btn = egui::Button::new(
                        RichText::new("SETTINGS")
                            .monospace()
                            .strong()
                            .size(11.5)
                            .color(TEXT_BRIGHT),
                    )
                    .min_size(Vec2::new(ui.available_width(), 32.0));
                    if ui.add(settings_btn).clicked() {
                        self.open_settings();
                    }
                });
            });
    }

    fn export_saved_file(&mut self, sess: &SessionMetadata, as_md: bool) {
        let src = if as_md {
            sess.markdown_file.as_deref()
        } else {
            sess.txt_file.as_deref()
        };
        let Some(src_path) = src.filter(|p| Path::new(p).exists()) else {
            self.status_text = "Session file not found on disk.".to_string();
            return;
        };
        let Ok(content) = fs::read_to_string(src_path) else {
            self.status_text = "Failed to read session file.".to_string();
            return;
        };
        let ext = if as_md { "md" } else { "txt" };
        if let Some(dest) = rfd::FileDialog::new()
            .set_file_name(&format!("{}.{ext}", sess.title))
            .add_filter(ext.to_uppercase(), &[ext])
            .save_file()
        {
            match fs::write(&dest, content) {
                Ok(_) => self.status_text = format!("Exported to {}", dest.display()),
                Err(e) => self.status_text = format!("Export error: {e}"),
            }
        }
    }

    fn render_meeting_banner(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut start_meeting: Option<DetectedMeeting> = None;
        let mut dismiss_meeting: Option<DetectedMeeting> = None;

        if let Some(alert) = &mut self.meeting_alert {
            let now = Instant::now();
            let dt = now.duration_since(alert.last_tick).as_secs_f32();
            alert.last_tick = now;
            if !alert.hovered {
                alert.remaining_secs -= dt;
            }
            if alert.remaining_secs <= 0.0 {
                dismiss_meeting = Some(alert.meeting.clone());
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
                let frame_resp = egui::Frame::new()
                    .fill(Color32::from_rgb(12, 22, 16))
                    .stroke(Stroke::new(1.0_f32, EMERALD))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "● AUTO-DETECT // {}",
                                        alert.meeting.app_type.to_uppercase()
                                    ))
                                    .monospace()
                                    .strong()
                                    .size(10.5)
                                    .color(EMERALD_BRIGHT),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "{} — Start real-time transcription?",
                                        alert.meeting.title
                                    ))
                                    .strong()
                                    .size(12.5)
                                    .color(Color32::WHITE),
                                );
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button(RichText::new("DISMISS").monospace().size(11.0)).clicked() {
                                    dismiss_meeting = Some(alert.meeting.clone());
                                }
                                let start_btn = egui::Button::new(
                                    RichText::new("▶ START TRANSCRIBE")
                                        .monospace()
                                        .strong()
                                        .size(11.0)
                                        .color(Color32::WHITE),
                                )
                                .fill(EMERALD_DARK)
                                .stroke(Stroke::new(1.0_f32, EMERALD_BRIGHT));
                                if ui.add(start_btn).clicked() {
                                    start_meeting = Some(alert.meeting.clone());
                                }
                            });
                        });

                        // 15s countdown progress bar
                        let frac = (alert.remaining_secs / alert.total_secs).clamp(0.0, 1.0);
                        ui.add_space(4.0);
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .desired_height(3.0)
                                .fill(EMERALD),
                        );
                    });
                alert.hovered = frame_resp.response.hovered();
                ui.add_space(8.0);
            }
        }

        if let Some(m) = start_meeting {
            self.meeting_alert = None;
            if let Ok(mut det) = self.meeting_detector.lock() {
                det.mark_recorded(&m);
            }
            if !self.turn_manager.turns.is_empty() && !self.is_recording {
                self.end_session();
            }
            self.session_title = format!("{}: {}", m.app_type, m.title);
            self.start_recording(ctx);
        } else if let Some(m) = dismiss_meeting {
            self.meeting_alert = None;
            if let Ok(mut det) = self.meeting_detector.lock() {
                det.dismiss_meeting(&m);
            }
        }
    }

    fn render_level_meter(ui: &mut egui::Ui, label: &str, level: f32, active: bool, color: Color32) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let text_col = if active { color } else { TEXT_DIM };
            ui.label(RichText::new(label).monospace().strong().size(10.5).color(text_col));
            let bar_w = 88.0;
            let bar_h = 8.0;
            let (rect, _) = ui.allocate_exact_size(Vec2::new(bar_w, bar_h), egui::Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, CornerRadius::same(2), BG_SURFACE);
            painter.rect_stroke(rect, CornerRadius::same(2), Stroke::new(1.0_f32, BORDER_SUBTLE), egui::StrokeKind::Outside);
            if active && level > 0.005 {
                let fill_w = (rect.width() * level.clamp(0.0, 1.0)).max(2.0);
                let fill_rect = egui::Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
                let fill_col = if level > 0.85 { CRIMSON } else { color };
                painter.rect_filled(fill_rect, CornerRadius::same(2), fill_col);
            }
        });
    }

    fn render_workspace(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_CANVAS)
                    .inner_margin(egui::Margin::symmetric(18, 14)),
            )
            .show(ctx, |ui| {
                // 1. Meeting auto-detect alert banner (if active)
                self.render_meeting_banner(ui, ctx);

                // 2. Top Control Bar
                ui.horizontal(|ui| {
                    if !self.sidebar_open {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("◧").size(13.0).color(TEXT_MUTED))
                                    .min_size(Vec2::new(28.0, 28.0)),
                            )
                            .on_hover_text("Expand Sidebar (Ctrl+B)")
                            .clicked()
                        {
                            self.sidebar_open = true;
                        }
                    }

                    ui.add(
                        egui::TextEdit::singleline(&mut self.session_title)
                            .hint_text("Session title (e.g. System Architecture Review)...")
                            .font(FontId::monospace(13.0))
                            .desired_width(270.0),
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // END button (when recording or paused)
                        if self.is_recording || self.is_paused {
                            let end_btn = egui::Button::new(
                                RichText::new("■ END")
                                    .monospace()
                                    .strong()
                                    .size(12.0)
                                    .color(Color32::WHITE),
                            )
                            .fill(CRIMSON)
                            .stroke(Stroke::new(1.0_f32, CRIMSON_BRIGHT))
                            .min_size(Vec2::new(84.0, 30.0));
                            if ui
                                .add(end_btn)
                                .on_hover_text("End session, save transcript, and start fresh")
                                .clicked()
                            {
                                self.end_session();
                            }
                        }

                        // START / PAUSE / RESUME button
                        let (rec_label, rec_fill, rec_stroke) = if self.is_recording {
                            ("⏸ PAUSE", AMBER_DARK, AMBER_BRIGHT)
                        } else if self.is_paused {
                            ("▶ RESUME", EMERALD_DARK, EMERALD_BRIGHT)
                        } else {
                            ("▶ START", EMERALD_DARK, EMERALD_BRIGHT)
                        };
                        let rec_btn = egui::Button::new(
                            RichText::new(rec_label)
                                .monospace()
                                .strong()
                                .size(12.0)
                                .color(Color32::WHITE),
                        )
                        .fill(rec_fill)
                        .stroke(Stroke::new(1.0_f32, rec_stroke))
                        .min_size(Vec2::new(104.0, 30.0));
                        if ui.add(rec_btn).clicked() {
                            self.toggle_recording(ctx);
                        }

                        // Timer readout
                        let dur_str =
                            SpeakerTurnManager::format_duration(self.current_elapsed_seconds());
                        egui::Frame::new()
                            .fill(BG_SURFACE)
                            .stroke(Stroke::new(1.0_f32, BORDER_CONTROL))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(egui::Margin::symmetric(10, 5))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(dur_str)
                                        .monospace()
                                        .strong()
                                        .size(13.0)
                                        .color(EMERALD_BRIGHT),
                                );
                            });
                    });
                });

                ui.add_space(8.0);

                // 3. Dual-Channel Device Strip & Independent Level Meters
                egui::Frame::new()
                    .fill(BG_SURFACE)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let locked = self.is_recording;

                            // System Audio (CH-02)
                            ui.add_enabled_ui(!locked, |ui| {
                                if ui
                                    .checkbox(
                                        &mut self.config.system_audio_enabled,
                                        RichText::new("CH-02 [System]")
                                            .monospace()
                                            .strong()
                                            .size(11.5)
                                            .color(AMBER_BRIGHT),
                                    )
                                    .changed()
                                {
                                    let _ = self.config.save_default();
                                }
                                let sys_selected = self
                                    .config
                                    .system_audio_device_id
                                    .as_deref()
                                    .and_then(|id| {
                                        self.loopback_devices
                                            .iter()
                                            .find(|d| d.id == id || d.name == id)
                                            .map(|d| d.name.as_str())
                                    })
                                    .unwrap_or("Default Output");
                                egui::ComboBox::from_id_salt("quick_sys_dev")
                                    .width(155.0)
                                    .selected_text(RichText::new(sys_selected).size(11.0))
                                    .show_ui(ui, |ui| {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.system_audio_device_id,
                                                None,
                                                "System Default Output",
                                            )
                                            .changed()
                                        {
                                            let _ = self.config.save_default();
                                        }
                                        for dev in &self.loopback_devices {
                                            if ui
                                                .selectable_value(
                                                    &mut self.config.system_audio_device_id,
                                                    Some(dev.id.clone()),
                                                    dev.display_label(),
                                                )
                                                .changed()
                                            {
                                                let _ = self.config.save_default();
                                            }
                                        }
                                    });
                            });

                            Self::render_level_meter(
                                ui,
                                "SYS",
                                self.system_rms,
                                self.is_recording && self.config.system_audio_enabled,
                                AMBER_BRIGHT,
                            );

                            ui.separator();

                            // Microphone (CH-01)
                            ui.add_enabled_ui(!locked, |ui| {
                                if ui
                                    .checkbox(
                                        &mut self.config.microphone_enabled,
                                        RichText::new("CH-01 [Mic]")
                                            .monospace()
                                            .strong()
                                            .size(11.5)
                                            .color(EMERALD_BRIGHT),
                                    )
                                    .changed()
                                {
                                    let _ = self.config.save_default();
                                }
                                let mic_selected = self
                                    .config
                                    .microphone_device_id
                                    .as_deref()
                                    .and_then(|id| {
                                        self.mic_devices
                                            .iter()
                                            .find(|d| d.id == id || d.name == id)
                                            .map(|d| d.name.as_str())
                                    })
                                    .unwrap_or("Default Mic");
                                egui::ComboBox::from_id_salt("quick_mic_dev")
                                    .width(155.0)
                                    .selected_text(RichText::new(mic_selected).size(11.0))
                                    .show_ui(ui, |ui| {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.microphone_device_id,
                                                None,
                                                "System Default Microphone",
                                            )
                                            .changed()
                                        {
                                            let _ = self.config.save_default();
                                        }
                                        for dev in &self.mic_devices {
                                            if ui
                                                .selectable_value(
                                                    &mut self.config.microphone_device_id,
                                                    Some(dev.id.clone()),
                                                    dev.display_label(),
                                                )
                                                .changed()
                                            {
                                                let _ = self.config.save_default();
                                            }
                                        }
                                    });
                            });

                            Self::render_level_meter(
                                ui,
                                "MIC",
                                self.mic_rms,
                                self.is_recording && self.config.microphone_enabled,
                                EMERALD_BRIGHT,
                            );

                            if !locked
                                && ui
                                    .small_button("↻")
                                    .on_hover_text("Refresh Windows WASAPI audio devices")
                                    .clicked()
                            {
                                self.refresh_devices();
                            }
                        });
                    });

                ui.add_space(8.0);

                // 4. Status Badge, Live Transcript Search, Speaker Controls & Export Row
                ui.horizontal(|ui| {
                    let (badge_txt, badge_bg, badge_fg, badge_border) = if self.is_recording {
                        ("● RECORDING", CRIMSON_BG, CRIMSON_BRIGHT, CRIMSON)
                    } else if self.is_paused {
                        (
                            "⏸ PAUSED",
                            Color32::from_rgb(38, 23, 4),
                            AMBER_BRIGHT,
                            AMBER_DARK,
                        )
                    } else {
                        ("READY", BG_SURFACE, EMERALD_BRIGHT, BORDER_CONTROL)
                    };

                    egui::Frame::new()
                        .fill(badge_bg)
                        .stroke(Stroke::new(1.0_f32, badge_border))
                        .corner_radius(CornerRadius::same(3))
                        .inner_margin(egui::Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(badge_txt)
                                    .monospace()
                                    .strong()
                                    .size(10.5)
                                    .color(badge_fg),
                            );
                        });

                    ui.add(
                        egui::TextEdit::singleline(&mut self.transcript_search)
                            .hint_text("Search transcript...")
                            .desired_width(180.0),
                    );
                    if !self.transcript_search.is_empty() && ui.small_button("✕").clicked() {
                        self.transcript_search.clear();
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(RichText::new("Export .txt").monospace().size(11.0)).clicked()
                        {
                            self.export_current(false);
                        }
                        if ui.button(RichText::new("Export .md").monospace().size(11.0)).clicked() {
                            self.export_current(true);
                        }
                        if ui
                            .button(RichText::new("Copy MD").monospace().size(11.0))
                            .on_hover_text("Copy current transcript as Markdown")
                            .clicked()
                        {
                            let title = self.session_title.trim().to_string();
                            let title = if title.is_empty() {
                                "Transcript".to_string()
                            } else {
                                title
                            };
                            let md = self.turn_manager.to_markdown(
                                &title,
                                Local::now(),
                                self.current_elapsed_seconds(),
                            );
                            self.copy_to_clipboard(&md, "Markdown transcript");
                        }
                        if ui
                            .button(RichText::new("Speakers").monospace().size(11.0))
                            .on_hover_text("Rename speakers & customize speaker colors")
                            .clicked()
                        {
                            self.open_speakers_modal();
                        }
                    });
                });

                ui.add_space(4.0);
                ui.label(
                    RichText::new(&self.status_text)
                        .monospace()
                        .size(11.0)
                        .color(TEXT_MUTED),
                );
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                // 5. Live Scrollable Transcript View
                let search_q = self.transcript_search.trim().to_lowercase();
                let mut edited_turns: Vec<(u64, String)> = Vec::new();
                let mut copy_turn_text: Option<String> = None;

                egui::ScrollArea::vertical()
                    .id_salt("transcript_scroll")
                    .auto_shrink([false, false])
                    .stick_to_bottom(self.scroll_to_bottom)
                    .show(ui, |ui| {
                        if self.turn_manager.turns.is_empty() {
                            ui.add_space(48.0);
                            ui.vertical_centered(|ui| {
                                egui::Frame::new()
                                    .fill(BG_SURFACE)
                                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(egui::Margin::same(22))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("READY TO TRANSCRIBE")
                                                .monospace()
                                                .strong()
                                                .size(13.0)
                                                .color(EMERALD_BRIGHT),
                                        );
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new(
                                                "Capture Windows System Audio (WASAPI Loopback) and Microphone independently.\n\
                                                 Indonesian, English, and Indoglish speech is transcribed verbatim via Gemini.",
                                            )
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                        );
                                        ui.add_space(10.0);
                                        let key_badge = if self.has_api_key {
                                            RichText::new("✓ Gemini API Key configured")
                                                .monospace()
                                                .size(11.5)
                                                .color(EMERALD_BRIGHT)
                                        } else {
                                            RichText::new("⚠ Configure Gemini API Key in Settings")
                                                .monospace()
                                                .size(11.5)
                                                .color(AMBER_BRIGHT)
                                        };
                                        ui.label(key_badge);
                                        ui.label(
                                            RichText::new(format!(
                                                "Model: {}  •  Language: {}",
                                                self.config.stt_model,
                                                self.config.language_mode.display_name()
                                            ))
                                            .monospace()
                                            .size(11.0)
                                            .color(TEXT_DIM),
                                        );
                                    });
                            });
                        } else {
                            let mut visible_count = 0usize;
                            for turn in &self.turn_manager.turns {
                                let full_text = turn.full_text();
                                if !search_q.is_empty()
                                    && !full_text.to_lowercase().contains(&search_q)
                                    && !turn.speaker.to_lowercase().contains(&search_q)
                                {
                                    continue;
                                }
                                visible_count += 1;

                                let [r, g, b] = self.turn_manager.color_for(&turn.speaker, turn.channel);
                                let accent = Color32::from_rgb(r, g, b);
                                let badge_bg = Color32::from_rgb(r / 7, g / 7, b / 7);
                                let border_col = Color32::from_rgb(r / 4, g / 4, b / 4);
                                let ch_tag = match turn.channel {
                                    ChannelOrigin::LocalMic => "CH-01",
                                    ChannelOrigin::RemoteSystem => "CH-02",
                                };
                                let ts = SpeakerTurnManager::format_duration(turn.start_time);

                                egui::Frame::new()
                                    .fill(BG_SURFACE)
                                    .stroke(Stroke::new(1.0_f32, border_col))
                                    .corner_radius(CornerRadius::same(5))
                                    .inner_margin(egui::Margin::symmetric(12, 10))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            egui::Frame::new()
                                                .fill(badge_bg)
                                                .stroke(Stroke::new(1.0_f32, accent))
                                                .corner_radius(CornerRadius::same(3))
                                                .inner_margin(egui::Margin::symmetric(7, 2))
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "[ {ch_tag} // {} ]",
                                                            turn.speaker
                                                        ))
                                                        .monospace()
                                                        .strong()
                                                        .size(10.5)
                                                        .color(accent),
                                                    );
                                                });

                                            ui.label(
                                                RichText::new(format!("[ {ts} ]"))
                                                    .monospace()
                                                    .size(11.0)
                                                    .color(TEXT_DIM),
                                            );

                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                if ui
                                                    .small_button(RichText::new("Copy").size(10.0))
                                                    .clicked()
                                                {
                                                    copy_turn_text = Some(full_text.clone());
                                                }
                                            });
                                        });

                                        ui.add_space(6.0);

                                        let mut editable = full_text.clone();
                                        let edit_resp = ui.add(
                                            egui::TextEdit::multiline(&mut editable)
                                                .frame(false)
                                                .desired_width(f32::INFINITY)
                                                .desired_rows(1)
                                                .text_color(TEXT_PRIMARY)
                                                .font(FontId::proportional(13.5)),
                                        );
                                        if edit_resp.changed() {
                                            edited_turns.push((turn.id, editable));
                                        }
                                    });
                                ui.add_space(8.0);
                            }

                            if visible_count == 0 {
                                ui.add_space(24.0);
                                ui.centered_and_justified(|ui| {
                                    ui.label(
                                        RichText::new("No transcript turns match your search.")
                                            .color(TEXT_DIM),
                                    );
                                });
                            }
                        }
                    });

                self.scroll_to_bottom = false;

                if !edited_turns.is_empty() {
                    for (id, text) in edited_turns {
                        self.turn_manager.update_turn_text(id, &text);
                    }
                    if !self.is_recording {
                        self.save_current_session();
                    }
                }
                if let Some(txt) = copy_turn_text {
                    self.copy_to_clipboard(&txt, "Turn text");
                }
            });
    }

    fn render_modals(&mut self, ctx: &egui::Context) {
        // 1. Settings Modal
        if self.settings_open {
            let mut open = self.settings_open;
            let mut save_clicked = false;
            let mut cancel_clicked = false;
            let mut test_key_req: Option<(String, String)> = None;
            let mut remove_key_clicked = false;
            let mut refresh_dev_clicked = false;

            egui::Window::new("Settings — Transcripter // Audio Lab")
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .default_width(560.0)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    if let Some(draft) = &mut self.settings_draft {
                        egui::ScrollArea::vertical()
                            .max_height(520.0)
                            .show(ui, |ui| {
                                // API KEY SECTION
                                ui.label(
                                    RichText::new("GEMINI API KEY (WINDOWS CREDENTIAL MANAGER)")
                                        .monospace()
                                        .strong()
                                        .size(11.0)
                                        .color(EMERALD),
                                );
                                ui.label(
                                    RichText::new(
                                        "Stored encrypted via Windows Credential Locker (DPAPI). Never written to plaintext config.",
                                    )
                                    .size(11.0)
                                    .color(TEXT_MUTED),
                                );
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut draft.api_key_input)
                                            .password(!draft.show_api_key)
                                            .hint_text("Paste your Google AI Studio Gemini API key...")
                                            .desired_width(360.0),
                                    );
                                    if ui
                                        .button(if draft.show_api_key { "Hide" } else { "Show" })
                                        .clicked()
                                    {
                                        draft.show_api_key = !draft.show_api_key;
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.add_enabled_ui(!draft.testing_connection, |ui| {
                                        if ui
                                            .button(if draft.testing_connection {
                                                "Testing..."
                                            } else {
                                                "Test Connection"
                                            })
                                            .clicked()
                                        {
                                            draft.testing_connection = true;
                                            draft.test_result = None;
                                            test_key_req = Some((
                                                draft.api_key_input.clone(),
                                                draft.stt_model.clone(),
                                            ));
                                        }
                                    });
                                    if ui
                                        .button(RichText::new("Remove Key").color(CRIMSON_BRIGHT))
                                        .clicked()
                                    {
                                        remove_key_clicked = true;
                                        draft.api_key_input.clear();
                                        draft.test_result = Some(Err("API key removed.".to_string()));
                                    }
                                    if let Some(res) = &draft.test_result {
                                        match res {
                                            Ok(ok) => {
                                                ui.label(
                                                    RichText::new(format!("✓ {ok}"))
                                                        .size(11.0)
                                                        .color(EMERALD_BRIGHT),
                                                );
                                            }
                                            Err(err) => {
                                                ui.label(
                                                    RichText::new(format!("✕ {err}"))
                                                        .size(11.0)
                                                        .color(CRIMSON_BRIGHT),
                                                );
                                            }
                                        }
                                    }
                                });

                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(8.0);

                                // AUDIO DEVICES
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("AUDIO DEVICES (WASAPI)")
                                            .monospace()
                                            .strong()
                                            .size(11.0)
                                            .color(EMERALD),
                                    );
                                    if ui.small_button("Refresh").clicked() {
                                        refresh_dev_clicked = true;
                                    }
                                });
                                egui::Grid::new("settings_audio_grid")
                                    .num_columns(2)
                                    .spacing([12.0, 6.0])
                                    .show(ui, |ui| {
                                        ui.label("System Audio (Loopback):");
                                        let sys_label = draft
                                            .system_device_id
                                            .as_deref()
                                            .and_then(|id| {
                                                self.loopback_devices
                                                    .iter()
                                                    .find(|d| d.id == id || d.name == id)
                                                    .map(|d| d.display_label())
                                            })
                                            .unwrap_or_else(|| "System Default Output".to_string());
                                        egui::ComboBox::from_id_salt("settings_sys_combo")
                                            .width(300.0)
                                            .selected_text(sys_label)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut draft.system_device_id,
                                                    None,
                                                    "System Default Output",
                                                );
                                                for d in &self.loopback_devices {
                                                    ui.selectable_value(
                                                        &mut draft.system_device_id,
                                                        Some(d.id.clone()),
                                                        d.display_label(),
                                                    );
                                                }
                                            });
                                        ui.end_row();

                                        ui.label("Microphone:");
                                        let mic_label = draft
                                            .mic_device_id
                                            .as_deref()
                                            .and_then(|id| {
                                                self.mic_devices
                                                    .iter()
                                                    .find(|d| d.id == id || d.name == id)
                                                    .map(|d| d.display_label())
                                            })
                                            .unwrap_or_else(|| {
                                                "System Default Microphone".to_string()
                                            });
                                        egui::ComboBox::from_id_salt("settings_mic_combo")
                                            .width(300.0)
                                            .selected_text(mic_label)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut draft.mic_device_id,
                                                    None,
                                                    "System Default Microphone",
                                                );
                                                for d in &self.mic_devices {
                                                    ui.selectable_value(
                                                        &mut draft.mic_device_id,
                                                        Some(d.id.clone()),
                                                        d.display_label(),
                                                    );
                                                }
                                            });
                                        ui.end_row();
                                    });

                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(8.0);

                                // SPEECH, MODEL & VAD
                                ui.label(
                                    RichText::new("SPEECH, MODEL & VAD TUNING")
                                        .monospace()
                                        .strong()
                                        .size(11.0)
                                        .color(EMERALD),
                                );
                                egui::Grid::new("settings_ai_grid")
                                    .num_columns(2)
                                    .spacing([12.0, 6.0])
                                    .show(ui, |ui| {
                                        ui.label("Gemini STT Model:");
                                        egui::ComboBox::from_id_salt("settings_model_combo")
                                            .width(240.0)
                                            .selected_text(&draft.stt_model)
                                            .show_ui(ui, |ui| {
                                                for &m in AVAILABLE_MODELS {
                                                    ui.selectable_value(
                                                        &mut draft.stt_model,
                                                        m.to_string(),
                                                        m,
                                                    );
                                                }
                                            });
                                        ui.end_row();

                                        ui.label("Language Mode:");
                                        egui::ComboBox::from_id_salt("settings_lang_combo")
                                            .width(240.0)
                                            .selected_text(draft.language_mode.display_name())
                                            .show_ui(ui, |ui| {
                                                for &mode in LanguageMode::ALL {
                                                    ui.selectable_value(
                                                        &mut draft.language_mode,
                                                        mode,
                                                        mode.display_name(),
                                                    );
                                                }
                                            });
                                        ui.end_row();

                                        ui.label("VAD Pause Threshold (sec):");
                                        ui.add(
                                            egui::Slider::new(&mut draft.vad_silence_sec, 0.5..=4.0)
                                                .step_by(0.1)
                                                .suffix(" s"),
                                        );
                                        ui.end_row();

                                        ui.label("Min Segment Duration:");
                                        ui.add(
                                            egui::Slider::new(&mut draft.min_segment_sec, 1.0..=15.0)
                                                .step_by(0.5)
                                                .suffix(" s"),
                                        );
                                        ui.end_row();

                                        ui.label("Max Segment Duration:");
                                        ui.add(
                                            egui::Slider::new(&mut draft.max_segment_sec, 8.0..=45.0)
                                                .step_by(1.0)
                                                .suffix(" s"),
                                        );
                                        ui.end_row();

                                        ui.label("Voice Energy Threshold (RMS):");
                                        ui.add(
                                            egui::Slider::new(
                                                &mut draft.energy_threshold,
                                                100.0..=2000.0,
                                            )
                                            .step_by(25.0),
                                        );
                                        ui.end_row();

                                        ui.label("Pre-Roll Buffer:");
                                        ui.add(
                                            egui::Slider::new(&mut draft.pre_roll_ms, 0..=800)
                                                .step_by(50.0)
                                                .suffix(" ms"),
                                        );
                                        ui.end_row();

                                        ui.label("Speaker Turn Merge Timeout:");
                                        ui.add(
                                            egui::Slider::new(
                                                &mut draft.speaker_turn_timeout,
                                                2.0..=20.0,
                                            )
                                            .step_by(1.0)
                                            .suffix(" s"),
                                        );
                                        ui.end_row();
                                    });

                                ui.checkbox(
                                    &mut draft.ai_post_processing,
                                    "Enable Conservative AI Post-Processing (Punctuation & Typos)",
                                );
                                ui.checkbox(
                                    &mut draft.auto_detect_meetings,
                                    "Auto-detect active meetings (Google Meet, Teams, Zoom, Webex, Discord)",
                                );

                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(8.0);

                                // WINDOWS STARTUP & TRAY
                                ui.label(
                                    RichText::new("WINDOWS STARTUP & SYSTEM TRAY")
                                        .monospace()
                                        .strong()
                                        .size(11.0)
                                        .color(EMERALD),
                                );
                                ui.checkbox(
                                    &mut draft.launch_at_startup,
                                    "Launch Transcripter automatically at Windows startup",
                                );
                                ui.checkbox(
                                    &mut draft.start_minimized,
                                    "Start minimized to System Tray on boot",
                                );
                                ui.checkbox(
                                    &mut draft.minimize_to_tray_on_close,
                                    "Minimize to System Tray instead of exiting when closing window",
                                );
                                ui.horizontal(|ui| {
                                    if ui.button("Create Desktop Shortcut").clicked() {
                                        draft.shortcut_status = Some(create_shortcut(false));
                                    }
                                    if ui.button("Create Start Menu Shortcut").clicked() {
                                        draft.shortcut_status = Some(create_shortcut(true));
                                    }
                                });
                                if let Some(sc_res) = &draft.shortcut_status {
                                    match sc_res {
                                        Ok(p) => {
                                            ui.label(
                                                RichText::new(format!("✓ Shortcut created: {p}"))
                                                    .size(11.0)
                                                    .color(EMERALD_BRIGHT),
                                            );
                                        }
                                        Err(e) => {
                                            ui.label(
                                                RichText::new(format!("✕ {e}"))
                                                    .size(11.0)
                                                    .color(CRIMSON_BRIGHT),
                                            );
                                        }
                                    }
                                }
                            });

                        ui.add_space(10.0);
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let save_btn = egui::Button::new(
                                    RichText::new("SAVE SETTINGS")
                                        .monospace()
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(EMERALD_DARK)
                                .stroke(Stroke::new(1.0_f32, EMERALD_BRIGHT));
                                if ui.add(save_btn).clicked() {
                                    save_clicked = true;
                                }
                                if ui.button("Cancel").clicked() {
                                    cancel_clicked = true;
                                }
                            });
                        });
                    }
                });

            if refresh_dev_clicked {
                self.refresh_devices();
            }
            if remove_key_clicked {
                let _ = CredentialManager::delete_api_key();
                self.has_api_key = CredentialManager::has_api_key();
            }
            if let Some((key, model)) = test_key_req {
                let tx = self.event_tx.clone();
                let ctx_clone = ctx.clone();
                let _ = thread::spawn(move || {
                    let res = GeminiSTTEngine::test_api_key(&key, &model);
                    let _ = tx.send(AppEvent::ConnectionTestResult(res));
                    ctx_clone.request_repaint();
                });
            }
            if save_clicked {
                if let Some(draft) = self.settings_draft.take() {
                    if !draft.api_key_input.trim().is_empty() {
                        let _ = CredentialManager::save_api_key(&draft.api_key_input);
                    }
                    self.config.system_audio_device_id = draft.system_device_id;
                    self.config.microphone_device_id = draft.mic_device_id;
                    self.config.stt_model = draft.stt_model;
                    self.config.language_mode = draft.language_mode;
                    self.config.ai_post_processing_enabled = draft.ai_post_processing;
                    self.config.auto_detect_meetings = draft.auto_detect_meetings;
                    self.config.audio.vad_silence_seconds = draft.vad_silence_sec;
                    self.config.audio.min_segment_seconds = draft.min_segment_sec;
                    self.config.audio.max_segment_seconds =
                        draft.max_segment_sec.max(draft.min_segment_sec + 2.0);
                    self.config.audio.energy_threshold = draft.energy_threshold;
                    self.config.audio.pre_roll_ms = draft.pre_roll_ms;
                    self.config.audio.speaker_turn_timeout = draft.speaker_turn_timeout;
                    self.config.launch_at_startup = draft.launch_at_startup;
                    self.config.start_minimized_to_tray = draft.start_minimized;
                    self.config.minimize_to_tray_on_close = draft.minimize_to_tray_on_close;

                    self.turn_manager.turn_timeout_sec = draft.speaker_turn_timeout;
                    let _ = set_startup_enabled(
                        self.config.launch_at_startup,
                        self.config.start_minimized_to_tray,
                    );
                    if let Ok(mut det) = self.meeting_detector.lock() {
                        det.set_enabled(self.config.auto_detect_meetings);
                    }
                    if !self.config.auto_detect_meetings {
                        self.meeting_alert = None;
                    }
                    let _ = self.config.save_default();
                    self.has_api_key = CredentialManager::has_api_key();
                    self.status_text = "Settings saved.".to_string();
                }
                self.settings_open = false;
            } else if cancel_clicked || !open {
                self.settings_open = false;
                self.settings_draft = None;
            }
        }

        // 2. Speaker Rename & Color Mapping Modal
        if self.speakers_modal_open {
            let mut open = self.speakers_modal_open;
            let mut apply_renames: Vec<(String, String)> = Vec::new();
            let mut updated_colors: Vec<(String, [u8; 3])> = Vec::new();

            egui::Window::new("Speakers — Labels & Colors")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(430.0)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new("DEFAULT CHANNEL SPEAKER LABELS")
                            .monospace()
                            .strong()
                            .size(10.5)
                            .color(EMERALD),
                    );
                    egui::Grid::new("default_speaker_grid")
                        .num_columns(2)
                        .spacing([10.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("CH-01 (Microphone):");
                            if ui
                                .text_edit_singleline(&mut self.config.local_speaker_name)
                                .changed()
                            {
                                let _ = self.config.save_default();
                            }
                            ui.end_row();
                            ui.label("CH-02 (System Audio):");
                            if ui
                                .text_edit_singleline(&mut self.config.remote_speaker_name)
                                .changed()
                            {
                                let _ = self.config.save_default();
                            }
                            ui.end_row();
                        });

                    let speakers = self.turn_manager.unique_speakers();
                    if !speakers.is_empty() {
                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("CURRENT TRANSCRIPT SPEAKERS")
                                .monospace()
                                .strong()
                                .size(10.5)
                                .color(EMERALD),
                        );
                        for (orig_name, ch) in speakers {
                            let draft = self
                                .speaker_rename_drafts
                                .entry(orig_name.clone())
                                .or_insert_with(|| orig_name.clone());
                            let current_rgb = self.turn_manager.color_for(&orig_name, ch);
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(draft).desired_width(175.0));
                                for &(_, rgb) in SPEAKER_SWATCHES {
                                    let col = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                                    let is_sel = current_rgb == rgb;
                                    let btn = egui::Button::new(" ")
                                        .fill(col)
                                        .stroke(if is_sel {
                                            Stroke::new(2.0_f32, Color32::WHITE)
                                        } else {
                                            Stroke::NONE
                                        })
                                        .min_size(Vec2::new(18.0, 18.0));
                                    if ui.add(btn).clicked() {
                                        updated_colors.push((orig_name.clone(), rgb));
                                    }
                                }
                                if ui.small_button("Apply").clicked() {
                                    apply_renames.push((orig_name.clone(), draft.clone()));
                                }
                            });
                        }
                    }
                });

            let mut changed = false;
            for (name, rgb) in updated_colors {
                self.turn_manager.set_speaker_color(&name, rgb);
                self.config.speaker_colors.insert(name, rgb);
                changed = true;
            }
            for (old, new) in apply_renames {
                if self.turn_manager.rename_speaker(&old, &new) > 0 {
                    if let Some(rgb) = self.config.speaker_colors.remove(&old) {
                        self.config.speaker_colors.insert(new.clone(), rgb);
                    }
                    self.speaker_rename_drafts.remove(&old);
                    self.speaker_rename_drafts.insert(new.clone(), new);
                    changed = true;
                }
            }
            if changed {
                let _ = self.config.save_default();
                if !self.is_recording {
                    self.save_current_session();
                }
            }
            self.speakers_modal_open = open;
        }

        // 3. Rename Session Dialog
        if let Some((sess_id, mut draft_title)) = self.renaming_session.take() {
            let mut keep_open = true;
            let mut commit = false;
            egui::Window::new("Rename Session")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label("Enter new session title:");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut draft_title).desired_width(280.0),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        commit = true;
                        keep_open = false;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            commit = true;
                            keep_open = false;
                        }
                        if ui.button("Cancel").clicked() {
                            keep_open = false;
                        }
                    });
                });
            if commit && !draft_title.trim().is_empty() {
                if let Ok(Some(updated)) =
                    self.session_manager.rename_session(&sess_id, draft_title.trim())
                {
                    if self.active_session_id.as_deref() == Some(sess_id.as_str()) {
                        self.session_title = updated.title.clone();
                    }
                    self.sessions = self.session_manager.list_sessions();
                    self.status_text = format!("Renamed session to '{}'", updated.title);
                }
            } else if keep_open {
                self.renaming_session = Some((sess_id, draft_title));
            }
        }

        // 4. Delete Session Confirmation Dialog
        if let Some(meta) = self.pending_delete_session.take() {
            let mut keep_open = true;
            let mut confirmed = false;
            egui::Window::new("Delete Session")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Permanently delete '{}' and its saved transcript files?",
                        meta.title
                    ));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let del_btn = egui::Button::new(
                            RichText::new("Delete").strong().color(Color32::WHITE),
                        )
                        .fill(CRIMSON);
                        if ui.add(del_btn).clicked() {
                            confirmed = true;
                            keep_open = false;
                        }
                        if ui.button("Cancel").clicked() {
                            keep_open = false;
                        }
                    });
                });
            if confirmed {
                if self.session_manager.delete_session(&meta.id).unwrap_or(false) {
                    if self.active_session_id.as_deref() == Some(meta.id.as_str()) {
                        self.prepare_new_session(None);
                    }
                    self.sessions = self.session_manager.list_sessions();
                    self.status_text = format!("Deleted session '{}'", meta.title);
                }
            } else if keep_open {
                self.pending_delete_session = Some(meta);
            }
        }
    }
}

impl eframe::App for TranscripterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Handle silent startup launch (`--startup` / `--minimized`)
        if !self.start_hidden_applied && self.start_minimized_arg && self.tray.is_some() {
            self.start_hidden_applied = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        // Intercept window close if "Minimize to System Tray on close" is enabled
        if ctx.input(|i| i.viewport().close_requested())
            && !self.force_quit
            && self.config.minimize_to_tray_on_close
            && self.tray.is_some()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        // Global in-app shortcuts (`Ctrl+B` sidebar toggle, `Esc` close modals)
        ctx.input(|i| {
            if i.modifiers.ctrl && i.key_pressed(egui::Key::B) {
                self.sidebar_open = !self.sidebar_open;
            }
            if i.key_pressed(egui::Key::Escape) {
                self.settings_open = false;
                self.settings_draft = None;
                self.speakers_modal_open = false;
                self.renaming_session = None;
                self.pending_delete_session = None;
            }
        });

        self.process_background_events(ctx);

        if self.sidebar_open {
            self.render_sidebar(ctx);
        }
        self.render_workspace(ctx);
        self.render_modals(ctx);

        // Smooth animation & live VU meter + timer refresh while recording
        if self.is_recording {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else {
            // Keep low-overhead tick for tray/event responsiveness
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.meeting_stop.store(true, Ordering::SeqCst);
        if self.is_recording {
            self.end_session();
        } else {
            self.stop_pipeline(false);
        }
    }
}

//! Application configuration and persistent preferences stored in `%APPDATA%\Transcripter\config.json`.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_STT_MODEL: &str = "gemini-2.5-flash";

pub const AVAILABLE_MODELS: &[&str] = &[
    "gemini-2.5-flash",
    "gemini-2.5-flash-lite",
    "gemini-2.5-pro",
    "gemini-2.0-flash",
    "gemini-flash-latest",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum LanguageMode {
    #[default]
    AutoIndoglish,
    Indonesian,
    English,
}

impl LanguageMode {
    pub const ALL: &'static [LanguageMode] = &[
        LanguageMode::AutoIndoglish,
        LanguageMode::Indonesian,
        LanguageMode::English,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            LanguageMode::AutoIndoglish => "Auto (ID / EN / Indoglish)",
            LanguageMode::Indonesian => "Indonesian (Bahasa Indonesia)",
            LanguageMode::English => "English",
        }
    }
}

/// Returns `%APPDATA%\Transcripter` (or fallback `$HOME/.transcripter`), ensuring it exists.
pub fn get_app_data_dir() -> PathBuf {
    let base_dir = if let Ok(app_data) = std::env::var("APPDATA") {
        PathBuf::from(app_data).join("Transcripter")
    } else if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        PathBuf::from(home).join(".transcripter")
    } else {
        PathBuf::from(".transcripter")
    };
    let _ = fs::create_dir_all(&base_dir);
    base_dir
}

/// Directory where saved Markdown and Plain Text transcripts are stored.
pub fn get_transcripts_dir() -> PathBuf {
    let dir = get_app_data_dir().join("transcripts");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Directory where diagnostic logs are stored.
pub fn get_logs_dir() -> PathBuf {
    let dir = get_app_data_dir().join("logs");
    let _ = fs::create_dir_all(&dir);
    dir
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AudioSettings {
    pub sample_rate: u32,
    pub chunk_ms: u32,
    pub vad_silence_seconds: f64,
    pub min_segment_seconds: f64,
    pub max_segment_seconds: f64,
    pub energy_threshold: f32,
    pub pre_roll_ms: u32,
    pub speaker_turn_timeout: f64,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            sample_rate: 16_000,
            chunk_ms: 30,
            vad_silence_seconds: 1.5,
            min_segment_seconds: 5.0,
            max_segment_seconds: 25.0,
            energy_threshold: 300.0,
            pre_roll_ms: 300,
            speaker_turn_timeout: 7.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppConfig {
    /// Selected WASAPI render (loopback) device friendly name or ID (`None` = system default).
    pub system_audio_device_id: Option<String>,
    /// Selected WASAPI capture (microphone) device friendly name or ID (`None` = system default).
    pub microphone_device_id: Option<String>,

    /// Audio source toggles.
    pub system_audio_enabled: bool,
    pub microphone_enabled: bool,

    /// STT & AI settings.
    pub stt_model: String,
    pub language_mode: LanguageMode,
    pub ai_post_processing_enabled: bool,
    pub auto_detect_meetings: bool,

    /// Windows startup & tray integration.
    pub launch_at_startup: bool,
    pub start_minimized_to_tray: bool,
    pub minimize_to_tray_on_close: bool,

    /// Default speaker display names & custom RGB colors (`[r, g, b]`).
    pub local_speaker_name: String,
    pub remote_speaker_name: String,
    pub speaker_colors: HashMap<String, [u8; 3]>,

    /// Audio engine & VAD tuning.
    pub audio: AudioSettings,
}

impl Default for AppConfig {
    fn default() -> Self {
        let mut speaker_colors = HashMap::new();
        speaker_colors.insert("Speaker 1 (You)".to_string(), [52, 211, 153]); // Emerald #34d399
        speaker_colors.insert("Speaker 2 (Remote)".to_string(), [251, 191, 36]); // Amber #fbbf24

        Self {
            system_audio_device_id: None,
            microphone_device_id: None,
            system_audio_enabled: true,
            microphone_enabled: true,
            stt_model: DEFAULT_STT_MODEL.to_string(),
            language_mode: LanguageMode::AutoIndoglish,
            ai_post_processing_enabled: true,
            auto_detect_meetings: true,
            launch_at_startup: false,
            start_minimized_to_tray: true,
            minimize_to_tray_on_close: false,
            local_speaker_name: "Speaker 1 (You)".to_string(),
            remote_speaker_name: "Speaker 2 (Remote)".to_string(),
            speaker_colors,
            audio: AudioSettings::default(),
        }
    }
}

impl AppConfig {
    pub fn default_config_path() -> PathBuf {
        get_app_data_dir().join("config.json")
    }

    pub fn load_default() -> Self {
        Self::load_from(&Self::default_config_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };

        let mut cfg: AppConfig = serde_json::from_str(&raw).unwrap_or_default();

        // Normalize legacy non-existent or deprecated model IDs from older Python configs
        if cfg.stt_model.trim().is_empty()
            || cfg.stt_model.contains("1.5")
            || cfg.stt_model.contains("3.5")
            || cfg.stt_model.contains("3.6")
        {
            cfg.stt_model = DEFAULT_STT_MODEL.to_string();
        }

        // Apply sensible bounds to VAD parameters
        cfg.audio.vad_silence_seconds = cfg.audio.vad_silence_seconds.clamp(0.4, 6.0);
        cfg.audio.min_segment_seconds = cfg.audio.min_segment_seconds.clamp(1.0, 20.0);
        cfg.audio.max_segment_seconds = cfg
            .audio
            .max_segment_seconds
            .clamp(cfg.audio.min_segment_seconds + 2.0, 60.0);
        cfg.audio.energy_threshold = cfg.audio.energy_threshold.clamp(50.0, 5000.0);

        cfg
    }

    pub fn save_default(&self) -> Result<(), String> {
        self.save_to(&Self::default_config_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create config directory: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {e}"))?;
        fs::write(path, json).map_err(|e| format!("Failed to write config file: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_values_are_valid() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.stt_model, "gemini-2.5-flash");
        assert!(cfg.system_audio_enabled);
        assert!(cfg.microphone_enabled);
        assert!(cfg.auto_detect_meetings);
        assert!(cfg.ai_post_processing_enabled);
        assert_eq!(cfg.audio.sample_rate, 16_000);
        assert!((cfg.audio.vad_silence_seconds - 1.5).abs() < f64::EPSILON);
    }

    #[test]
    fn config_round_trip_serialization() {
        let tmp = std::env::temp_dir().join(format!(
            "transcripter_cfg_test_{}.json",
            uuid::Uuid::new_v4()
        ));
        let mut cfg = AppConfig::default();
        cfg.stt_model = "gemini-2.5-flash-lite".to_string();
        cfg.language_mode = LanguageMode::Indonesian;
        cfg.auto_detect_meetings = false;
        cfg.audio.vad_silence_seconds = 2.2;
        cfg.local_speaker_name = "Alice".to_string();

        cfg.save_to(&tmp).expect("save config");
        let loaded = AppConfig::load_from(&tmp);
        let _ = fs::remove_file(&tmp);

        assert_eq!(loaded.stt_model, "gemini-2.5-flash-lite");
        assert_eq!(loaded.language_mode, LanguageMode::Indonesian);
        assert!(!loaded.auto_detect_meetings);
        assert!((loaded.audio.vad_silence_seconds - 2.2).abs() < 1e-6);
        assert_eq!(loaded.local_speaker_name, "Alice");
    }

    #[test]
    fn legacy_python_config_migrates_cleanly() {
        let tmp = std::env::temp_dir().join(format!(
            "transcripter_legacy_cfg_{}.json",
            uuid::Uuid::new_v4()
        ));
        let legacy_json = r#"{
            "stt_model": "gemini-3.5-flash-lite",
            "auto_detect_meetings": true,
            "system_audio_enabled": false
        }"#;
        fs::write(&tmp, legacy_json).unwrap();

        let loaded = AppConfig::load_from(&tmp);
        let _ = fs::remove_file(&tmp);

        assert_eq!(loaded.stt_model, DEFAULT_STT_MODEL);
        assert!(loaded.auto_detect_meetings);
        assert!(!loaded.system_audio_enabled);
        assert!(loaded.microphone_enabled);
    }
}

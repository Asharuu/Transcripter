//! Direct Google Gemini REST API Speech-to-Text Client (`reqwest` + `base64` + `serde_json`).
//!
//! Encodes 16kHz 16-bit mono PCM speech segments into WAV via `hound`, base64-encodes them as
//! `inline_data`, and calls `v1beta/models/{model}:generateContent` with verbatim Indonesian,
//! English, and Indoglish code-switching instructions.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::time::Duration;

use crate::audio::synchronizer::encode_wav_pcm16;
use crate::core::config::LanguageMode;
use crate::core::credentials::CredentialManager;

const GEMINI_API_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/models";

pub fn system_prompt_for_language(language: LanguageMode) -> &'static str {
    match language {
        LanguageMode::AutoIndoglish => {
            "You are a verbatim speech-to-text transcriber specializing in Indonesian, English, \
             and mixed Indonesian-English (Indoglish) speech. \
             Transcribe exactly what is spoken. Preserve all technical terms, coding terms, \
             and conversational code-switching naturally as uttered. \
             DO NOT translate into another language. \
             DO NOT summarize or rephrase. \
             DO NOT add conversational filler or explanations. \
             Return ONLY the plain transcribed text."
        }
        LanguageMode::Indonesian => {
            "You are a verbatim speech-to-text transcriber specializing in Bahasa Indonesia. \
             Transcribe exactly what is spoken in natural Indonesian while preserving any \
             English technical or coding terms spoken verbatim. \
             DO NOT translate, summarize, or rephrase. \
             Return ONLY the plain transcribed text."
        }
        LanguageMode::English => {
            "You are a verbatim speech-to-text transcriber specializing in English speech. \
             Transcribe exactly what is spoken verbatim, preserving all technical terms. \
             DO NOT translate, summarize, or rephrase. \
             Return ONLY the plain transcribed text."
        }
    }
}

/// Strip stray SRT timestamp lines (`00:00:01,000 --> 00:00:04,500`) and isolated sequence numbers.
pub fn clean_stt_output(raw: &str) -> String {
    let mut cleaned_lines: Vec<&str> = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Skip SRT cue timing lines like "00:00:01,000 --> 00:00:04,500"
        if trimmed.contains("-->") && trimmed.contains(':') {
            continue;
        }
        // Skip isolated numeric SRT index lines
        if trimmed.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        cleaned_lines.push(trimmed);
    }
    cleaned_lines.join(" ").trim().to_string()
}

/// Extract concatenated text parts from a Gemini `generateContent` JSON response.
pub fn extract_candidate_text(json: &Value) -> Option<String> {
    let parts = json
        .get("candidates")?
        .as_array()?
        .first()?
        .get("content")?
        .get("parts")?
        .as_array()?;

    let mut out = String::new();
    for part in parts {
        if let Some(t) = part.get("text").and_then(Value::as_str) {
            if !out.is_empty() && !t.starts_with(' ') {
                out.push(' ');
            }
            out.push_str(t);
        }
    }
    let trimmed = out.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

pub struct GeminiSTTEngine {
    client: Client,
    pub model_name: String,
    pub language_mode: LanguageMode,
}

impl GeminiSTTEngine {
    pub fn new(model_name: impl Into<String>, language_mode: LanguageMode) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(45))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            client,
            model_name: model_name.into(),
            language_mode,
        }
    }

    /// Build the Gemini REST `generateContent` JSON body for inline WAV audio.
    pub fn build_request_body(&self, wav_bytes: &[u8]) -> Value {
        let encoded_audio = BASE64.encode(wav_bytes);
        json!({
            "system_instruction": {
                "parts": [{ "text": system_prompt_for_language(self.language_mode) }]
            },
            "contents": [{
                "parts": [
                    {
                        "inline_data": {
                            "mime_type": "audio/wav",
                            "data": encoded_audio
                        }
                    },
                    {
                        "text": "Transcribe the spoken audio verbatim according to the system instructions."
                    }
                ]
            }],
            "generationConfig": {
                "temperature": 0.0
            }
        })
    }

    /// Transcribe 16kHz 16-bit mono PCM samples into verbatim text via Gemini REST API.
    pub fn transcribe(&self, pcm_samples: &[i16], sample_rate: u32) -> String {
        // Skip audio shorter than 0.5 seconds
        if pcm_samples.len() < (sample_rate as usize / 2) {
            return String::new();
        }

        let Some(api_key) = CredentialManager::get_api_key() else {
            return "[Gemini API key belum dikonfigurasi di Settings]".to_string();
        };

        let wav_bytes = match encode_wav_pcm16(pcm_samples, sample_rate) {
            Ok(b) => b,
            Err(e) => return format!("[WAV encoding error: {e}]"),
        };

        let url = format!("{}/{}:generateContent", GEMINI_API_BASE, self.model_name.trim());
        let body = self.build_request_body(&wav_bytes);

        let resp = match self
            .client
            .post(&url)
            .header("x-goog-api-key", &api_key)
            .json(&body)
            .send()
        {
            Ok(r) => r,
            Err(e) => return format!("[Gagal menghubungi Gemini API: {}]", truncate_err(&e.to_string(), 80)),
        };

        let status = resp.status();
        let text_body = resp.text().unwrap_or_default();

        if !status.is_success() {
            return map_http_error(status.as_u16(), &text_body);
        }

        match serde_json::from_str::<Value>(&text_body) {
            Ok(val) => extract_candidate_text(&val)
                .map(|t| clean_stt_output(&t))
                .unwrap_or_default(),
            Err(e) => format!("[Gagal parsing respons Gemini: {}]", truncate_err(&e.to_string(), 60)),
        }
    }

    /// Lightweight API key & model connectivity verification (`GET /v1beta/models/{model}`).
    pub fn test_api_key(api_key: &str, model_name: &str) -> Result<String, String> {
        let clean_key = api_key.trim();
        if clean_key.is_empty() {
            return Err("API key cannot be empty.".to_string());
        }
        let model = if model_name.trim().is_empty() {
            "gemini-2.5-flash"
        } else {
            model_name.trim()
        };

        let client = Client::builder()
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|e| format!("HTTP client error: {e}"))?;

        let url = format!("{GEMINI_API_BASE}/{model}");
        let resp = client
            .get(&url)
            .header("x-goog-api-key", clean_key)
            .send()
            .map_err(|e| format!("Connection failed: {e}"))?;

        let status = resp.status().as_u16();
        let body = resp.text().unwrap_or_default();

        match status {
            200..=299 => Ok(format!("API key valid. Connected to {model}.")),
            400 | 401 | 403 => {
                Err("Invalid API key or missing permission. Verify your Google AI Studio key.".to_string())
            }
            404 => Err(format!("Model '{model}' not found. Try 'gemini-2.5-flash'.")),
            429 => Err("Quota exceeded or rate limit reached on Gemini API.".to_string()),
            _ => Err(format!("HTTP {status}: {}", truncate_err(&body, 120))),
        }
    }
}

fn map_http_error(status: u16, body: &str) -> String {
    if status == 429 || body.contains("RESOURCE_EXHAUSTED") {
        "[Batas kuota Gemini API tercapai. Mohon tunggu sebentar...]".to_string()
    } else if status == 400 || status == 401 || status == 403 || body.contains("API_KEY_INVALID") {
        "[Kunci API Gemini tidak valid. Silakan periksa di Settings.]".to_string()
    } else if status == 503 || body.to_lowercase().contains("overloaded") {
        "[Server Gemini sedang sibuk. Mencoba kembali...]".to_string()
    } else {
        format!(
            "[Gagal mentranskripsi (HTTP {status}): {}]",
            truncate_err(body, 70)
        )
    }
}

fn truncate_err(s: &str, max_chars: usize) -> String {
    let compact: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    compact.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_timestamps_and_numbers_are_stripped() {
        let raw = "1\n00:00:00,000 --> 00:00:03,500\nHalo teman-teman, hari ini kita deploy ke production.\n2\n00:00:03,500 --> 00:00:06,000\nSilakan cek pipeline CI/CD.\n";
        assert_eq!(
            clean_stt_output(raw),
            "Halo teman-teman, hari ini kita deploy ke production. Silakan cek pipeline CI/CD."
        );
    }

    #[test]
    fn request_body_encodes_audio_wav_base64() {
        let engine = GeminiSTTEngine::new("gemini-2.5-flash", LanguageMode::AutoIndoglish);
        let body = engine.build_request_body(b"RIFFtest");
        let inline = &body["contents"][0]["parts"][0]["inline_data"];
        assert_eq!(inline["mime_type"], "audio/wav");
        assert_eq!(inline["data"], BASE64.encode(b"RIFFtest"));
        assert!(
            body["system_instruction"]["parts"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Indoglish")
        );
    }

    #[test]
    fn extract_candidate_text_parses_gemini_response() {
        let sample = json!({
            "candidates": [{
                "content": {
                    "parts": [
                        { "text": "Selamat pagi," },
                        { "text": "mari mulai standup." }
                    ]
                }
            }]
        });
        assert_eq!(
            extract_candidate_text(&sample).as_deref(),
            Some("Selamat pagi, mari mulai standup.")
        );
    }
}

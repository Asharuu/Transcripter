//! Conservative AI Post-Processor: Fixes punctuation, capitalization, and obvious typos
//! without summarizing, paraphrasing, or altering spoken words.

use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::time::Duration;

use crate::core::credentials::CredentialManager;
use crate::stt::gemini_stt::extract_candidate_text;

const GEMINI_API_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/models";

pub const POST_PROCESSOR_PROMPT: &str = r#"You are a strictly conservative transcript editor.
Your ONLY goal is to make the raw speech transcript readable by:
1. Adding proper punctuation (periods, commas, question marks).
2. Fixing capitalization (first words of sentences, proper nouns, acronyms like OOP, SQL, API).
3. Correcting obvious acoustic speech recognition misspellings when the intended word is unmistakable.
4. Preserving code-switching (Indonesian and English mixed together) exactly as spoken.

ABSOLUTE RESTRICTIONS:
- NEVER summarize or condense the text.
- NEVER paraphrase or rewrite the speaker's sentences.
- NEVER add information or explain what the speaker "probably meant".
- NEVER remove meaningful words or convert casual speech into formal academic prose.
- NEVER turn speech into lecture bullet points.
- If uncertain, leave the words exactly as originally transcribed.

Return ONLY the cleaned transcript with no preamble, quotes, or meta-comments."#;

/// Guard against runaway LLM hallucinations or unexpected condensation (>50% word-count divergence).
pub fn apply_length_guard(raw_input: &str, candidate_output: &str) -> String {
    let raw_trimmed = raw_input.trim();
    let cand_trimmed = candidate_output.trim();
    if cand_trimmed.is_empty() {
        return raw_trimmed.to_string();
    }

    let in_words = raw_trimmed.split_whitespace().count();
    let out_words = cand_trimmed.split_whitespace().count();
    if in_words == 0 {
        return raw_trimmed.to_string();
    }

    let max_allowed = (in_words as f64 * 1.5).ceil() as usize;
    let min_allowed = (in_words as f64 * 0.5).floor() as usize;
    if out_words > max_allowed || out_words < min_allowed {
        raw_trimmed.to_string()
    } else {
        cand_trimmed.to_string()
    }
}

/// Returns `true` if the raw text should bypass LLM post-processing (too short or bracketed error).
pub fn should_bypass_post_processing(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        return true;
    }
    trimmed.split_whitespace().count() < 3
}

pub struct ConservativePostProcessor {
    client: Client,
    pub model_name: String,
}

impl ConservativePostProcessor {
    pub fn new(model_name: impl Into<String>) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            client,
            model_name: model_name.into(),
        }
    }

    /// Clean raw transcription text conservatively, falling back to `raw_text` on any failure.
    pub fn process(&self, raw_text: &str) -> String {
        let clean_input = raw_text.trim();
        if should_bypass_post_processing(clean_input) {
            return clean_input.to_string();
        }

        let Some(api_key) = CredentialManager::get_api_key() else {
            return clean_input.to_string();
        };

        let url = format!("{}/{}:generateContent", GEMINI_API_BASE, self.model_name.trim());
        let body = json!({
            "system_instruction": {
                "parts": [{ "text": POST_PROCESSOR_PROMPT }]
            },
            "contents": [{
                "parts": [{ "text": clean_input }]
            }],
            "generationConfig": {
                "temperature": 0.0
            }
        });

        let Ok(resp) = self
            .client
            .post(&url)
            .header("x-goog-api-key", &api_key)
            .json(&body)
            .send()
        else {
            return clean_input.to_string();
        };

        if !resp.status().is_success() {
            return clean_input.to_string();
        }

        let Ok(val) = resp.json::<Value>() else {
            return clean_input.to_string();
        };

        match extract_candidate_text(&val) {
            Some(polished) => apply_length_guard(clean_input, &polished),
            None => clean_input.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bypasses_short_utterances_and_error_tags() {
        assert!(should_bypass_post_processing(""));
        assert!(should_bypass_post_processing("Halo Pak"));
        assert!(should_bypass_post_processing("[Batas kuota Gemini API tercapai.]"));
        assert!(!should_bypass_post_processing("hari ini kita bahas rust"));
    }

    #[test]
    fn length_guard_accepts_normal_cleanup_and_rejects_hallucinations() {
        let raw = "hari ini kita bahas arsitektur api dan database sql";
        let polished = "Hari ini kita bahas arsitektur API dan database SQL.";
        assert_eq!(apply_length_guard(raw, polished), polished);

        // Reject runaway hallucinated expansion
        let bloated = "Hari ini kita bahas arsitektur API dan database SQL secara mendalam termasuk berbagai pola microservice, Docker, Kubernetes, GraphQL, gRPC, dan observability modern di cloud.";
        assert_eq!(apply_length_guard(raw, bloated), raw);

        // Reject overly aggressive summarization
        let summarized = "Bahasan API.";
        assert_eq!(apply_length_guard(raw, summarized), raw);
    }
}

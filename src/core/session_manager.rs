//! Session Manager: Persistent history index (`sessions_index.json`) and
//! Markdown / Plain Text transcript file management.

use chrono::{DateTime, Local, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::core::config::{get_app_data_dir, get_transcripts_dir};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionMetadata {
    pub id: String,
    pub title: String,
    pub created_at: String, // ISO 8601 string
    pub duration_seconds: f64,
    pub system_audio_enabled: bool,
    pub microphone_enabled: bool,
    pub markdown_file: Option<String>,
    pub txt_file: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SessionManager {
    pub index_file: PathBuf,
    pub transcripts_dir: PathBuf,
}

impl Default for SessionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionManager {
    pub fn new() -> Self {
        Self::with_paths(
            get_app_data_dir().join("sessions_index.json"),
            get_transcripts_dir(),
        )
    }

    pub fn with_paths(index_file: PathBuf, transcripts_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&transcripts_dir);
        if let Some(parent) = index_file.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if !index_file.exists() {
            let _ = fs::write(&index_file, "[]");
        }
        Self {
            index_file,
            transcripts_dir,
        }
    }

    pub fn list_sessions(&self) -> Vec<SessionMetadata> {
        let Ok(raw) = fs::read_to_string(&self.index_file) else {
            return Vec::new();
        };
        let mut sessions: Vec<SessionMetadata> = serde_json::from_str(&raw).unwrap_or_default();
        sessions.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        sessions
    }

    fn write_index(&self, sessions: &[SessionMetadata]) -> Result<(), String> {
        let json = serde_json::to_string_pretty(sessions)
            .map_err(|e| format!("Failed to serialize sessions index: {e}"))?;
        fs::write(&self.index_file, json)
            .map_err(|e| format!("Failed to write sessions index: {e}"))
    }

    pub fn get_session(&self, session_id: &str) -> Option<SessionMetadata> {
        self.list_sessions()
            .into_iter()
            .find(|s| s.id == session_id)
    }

    pub fn save_or_update_session(
        &self,
        session_id: Option<&str>,
        title: &str,
        duration_seconds: f64,
        system_audio_enabled: bool,
        microphone_enabled: bool,
        markdown_text: &str,
        plain_text: &str,
    ) -> Result<SessionMetadata, String> {
        let id = session_id
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        let mut sessions = self.list_sessions();
        let existing = sessions.iter().find(|s| s.id == id).cloned();

        let (md_path, txt_path, created_at) = if let Some(prev) = existing {
            let md = prev
                .markdown_file
                .map(PathBuf::from)
                .unwrap_or_else(|| self.make_path(title, "md"));
            let txt = prev
                .txt_file
                .map(PathBuf::from)
                .unwrap_or_else(|| md.with_extension("txt"));
            (md, txt, prev.created_at)
        } else {
            let slug = Local::now().format("%Y%m%d_%H%M%S").to_string();
            let safe = sanitize_filename(title);
            let md = self.transcripts_dir.join(format!("{safe}_{slug}.md"));
            let txt = self.transcripts_dir.join(format!("{safe}_{slug}.txt"));
            (md, txt, Local::now().to_rfc3339())
        };

        fs::write(&md_path, markdown_text)
            .map_err(|e| format!("Failed to write markdown transcript: {e}"))?;
        fs::write(&txt_path, plain_text)
            .map_err(|e| format!("Failed to write text transcript: {e}"))?;

        let meta = SessionMetadata {
            id: id.clone(),
            title: title.to_string(),
            created_at,
            duration_seconds,
            system_audio_enabled,
            microphone_enabled,
            markdown_file: Some(md_path.to_string_lossy().into_owned()),
            txt_file: Some(txt_path.to_string_lossy().into_owned()),
        };

        if let Some(slot) = sessions.iter_mut().find(|s| s.id == id) {
            *slot = meta.clone();
        } else {
            sessions.push(meta.clone());
        }

        self.write_index(&sessions)?;
        Ok(meta)
    }

    pub fn rename_session(
        &self,
        session_id: &str,
        new_title: &str,
    ) -> Result<Option<SessionMetadata>, String> {
        let clean_title = new_title.trim();
        if clean_title.is_empty() {
            return Ok(None);
        }

        let mut sessions = self.list_sessions();
        let Some(target) = sessions.iter_mut().find(|s| s.id == session_id) else {
            return Ok(None);
        };
        target.title = clean_title.to_string();

        if let Some(md_file) = &target.markdown_file {
            if Path::new(md_file).exists() {
                if let Ok(content) = fs::read_to_string(md_file) {
                    let mut lines: Vec<String> = content.lines().map(ToString::to_string).collect();
                    if let Some(first) = lines.first_mut() {
                        if first.starts_with("# ") {
                            *first = format!("# {clean_title}");
                        }
                    }
                    let _ = fs::write(md_file, format!("{}\n", lines.join("\n")));
                }
            }
        }

        if let Some(txt_file) = &target.txt_file {
            if Path::new(txt_file).exists() {
                if let Ok(content) = fs::read_to_string(txt_file) {
                    let mut lines: Vec<String> = content.lines().map(ToString::to_string).collect();
                    if let Some(first) = lines.first_mut() {
                        *first = clean_title.to_string();
                    }
                    let _ = fs::write(txt_file, format!("{}\n", lines.join("\n")));
                }
            }
        }

        let updated = target.clone();
        self.write_index(&sessions)?;
        Ok(Some(updated))
    }

    pub fn delete_session(&self, session_id: &str) -> Result<bool, String> {
        let sessions = self.list_sessions();
        let mut remaining = Vec::with_capacity(sessions.len());
        let mut found = false;

        for s in sessions {
            if s.id == session_id {
                found = true;
                if let Some(md) = &s.markdown_file {
                    let _ = fs::remove_file(md);
                }
                if let Some(txt) = &s.txt_file {
                    let _ = fs::remove_file(txt);
                }
            } else {
                remaining.push(s);
            }
        }

        if found {
            self.write_index(&remaining)?;
        }
        Ok(found)
    }

    fn make_path(&self, title: &str, ext: &str) -> PathBuf {
        let slug = Local::now().format("%Y%m%d_%H%M%S").to_string();
        let safe = sanitize_filename(title);
        self.transcripts_dir.join(format!("{safe}_{slug}.{ext}"))
    }
}

fn sanitize_filename(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Transcript".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

/// Formats an ISO-8601 timestamp into concise relative time (`now`, `5m`, `3h`, `2d`, `Sep 03`).
pub fn format_relative_time(iso_str: &str) -> String {
    let now = Local::now();
    let parsed_local = DateTime::parse_from_rfc3339(iso_str)
        .map(|dt| dt.with_timezone(&Local))
        .or_else(|_| {
            // Support Python's naive `datetime.now().isoformat()` format without timezone offset
            NaiveDateTime::parse_from_str(iso_str, "%Y-%m-%dT%H:%M:%S%.f")
                .or_else(|_| NaiveDateTime::parse_from_str(iso_str, "%Y-%m-%dT%H:%M:%S"))
                .map(|naive| {
                    naive
                        .and_local_timezone(Local)
                        .single()
                        .unwrap_or(now)
                })
        });

    let Ok(dt) = parsed_local else {
        return String::new();
    };

    let diff_secs = (now - dt).num_seconds().max(0);
    if diff_secs < 60 {
        return "now".to_string();
    }
    let mins = diff_secs / 60;
    if mins < 60 {
        return format!("{mins}m");
    }
    let hours = mins / 60;
    if hours < 24 {
        return format!("{hours}h");
    }
    let days = hours / 24;
    if days < 30 {
        return format!("{days}d");
    }
    dt.format("%b %d").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn temp_session_manager() -> (PathBuf, SessionManager) {
        let dir = std::env::temp_dir().join(format!("transcripter_sess_{}", Uuid::new_v4()));
        let mgr = SessionManager::with_paths(dir.join("sessions_index.json"), dir.join("transcripts"));
        (dir, mgr)
    }

    #[test]
    fn create_rename_and_delete_session_lifecycle() {
        let (dir, mgr) = temp_session_manager();

        let created = mgr
            .save_or_update_session(
                None,
                "Initial Title",
                125.0,
                true,
                true,
                "# Initial Title\n\nSome content\n",
                "Initial Title\n\nSome content\n",
            )
            .expect("create session");
        assert_eq!(created.title, "Initial Title");
        assert!(Path::new(created.markdown_file.as_ref().unwrap()).exists());

        let renamed = mgr
            .rename_session(&created.id, "Updated Architecture Review")
            .expect("rename")
            .expect("session exists");
        assert_eq!(renamed.title, "Updated Architecture Review");

        let md = fs::read_to_string(renamed.markdown_file.as_ref().unwrap()).unwrap();
        assert!(md.starts_with("# Updated Architecture Review"));

        let deleted = mgr.delete_session(&created.id).expect("delete");
        assert!(deleted);
        assert!(!Path::new(renamed.markdown_file.as_ref().unwrap()).exists());
        assert!(mgr.list_sessions().is_empty());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn relative_time_formatting_handles_rfc3339_and_python_naive() {
        let now = Local::now();
        assert_eq!(format_relative_time(&now.to_rfc3339()), "now");
        assert_eq!(
            format_relative_time(&(now - Duration::minutes(5)).to_rfc3339()),
            "5m"
        );
        assert_eq!(
            format_relative_time(&(now - Duration::hours(3)).to_rfc3339()),
            "3h"
        );
        assert_eq!(
            format_relative_time(&(now - Duration::days(4)).naive_local().format("%Y-%m-%dT%H:%M:%S").to_string()),
            "4d"
        );
    }
}

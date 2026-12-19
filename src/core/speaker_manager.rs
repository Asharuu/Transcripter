//! Speaker Turn Manager: Aggregates continuous speech segments into cohesive speaker blocks,
//! handles speaker renaming & color mapping, and exports/imports Markdown & Plain Text.

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelOrigin {
    LocalMic,
    RemoteSystem,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpeakerTurn {
    pub id: u64,
    pub speaker: String,
    pub channel: ChannelOrigin,
    pub start_time: f64,
    pub end_time: f64,
    pub texts: Vec<String>,
    pub is_finalized: bool,
}

impl SpeakerTurn {
    /// Returns cleanly joined text across all merged segments in this turn.
    pub fn full_text(&self) -> String {
        self.texts
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Replaces the turn's text directly (used during interactive inline editing).
    pub fn update_text(&mut self, new_text: &str) {
        self.texts = vec![new_text.trim().to_string()];
    }
}

/// Manages chronological speaker turns, continuous pause merging, speaker rename, and colors.
#[derive(Debug, Clone)]
pub struct SpeakerTurnManager {
    pub turns: Vec<SpeakerTurn>,
    active_index: Option<usize>,
    next_id: u64,
    /// Optional timeout (seconds) after which even the same speaker starts a fresh turn.
    pub turn_timeout_sec: f64,
    /// Speaker display color mapping (`speaker_name -> [r, g, b]`).
    pub speaker_colors: HashMap<String, [u8; 3]>,
}

impl Default for SpeakerTurnManager {
    fn default() -> Self {
        Self::new(7.0)
    }
}

impl SpeakerTurnManager {
    pub fn new(turn_timeout_sec: f64) -> Self {
        let mut speaker_colors = HashMap::new();
        speaker_colors.insert("Speaker 1 (You)".to_string(), [52, 211, 153]);
        speaker_colors.insert("Speaker 2 (Remote)".to_string(), [251, 191, 36]);
        Self {
            turns: Vec::new(),
            active_index: None,
            next_id: 1,
            turn_timeout_sec,
            speaker_colors,
        }
    }

    /// Adds a transcribed segment.
    ///
    /// If the speaker matches the currently active unfinalized turn and the gap since
    /// `end_time` is within `turn_timeout_sec` (or `turn_timeout_sec <= 0`), merges into
    /// the same block. Otherwise finalizes the open turn and creates a new block.
    pub fn add_segment(
        &mut self,
        speaker: &str,
        channel: ChannelOrigin,
        text: &str,
        start_time: f64,
        end_time: f64,
    ) -> Option<&SpeakerTurn> {
        let clean = text.trim();
        if clean.is_empty() {
            return self.active_index.and_then(|idx| self.turns.get(idx));
        }

        let can_merge = if let Some(idx) = self.active_index {
            if let Some(active) = self.turns.get(idx) {
                let gap = (start_time - active.end_time).max(0.0);
                !active.is_finalized
                    && active.speaker == speaker
                    && (self.turn_timeout_sec <= 0.0 || gap <= self.turn_timeout_sec)
            } else {
                false
            }
        } else {
            false
        };

        if can_merge {
            let idx = self.active_index.unwrap();
            let active = &mut self.turns[idx];
            active.texts.push(clean.to_string());
            active.end_time = active.end_time.max(end_time);
            return self.turns.get(idx);
        }

        // Finalize previous turn if open
        if let Some(idx) = self.active_index {
            if let Some(prev) = self.turns.get_mut(idx) {
                prev.is_finalized = true;
            }
        }

        // Ensure speaker has a color assigned
        self.ensure_color(speaker, channel);

        let new_turn = SpeakerTurn {
            id: self.next_id,
            speaker: speaker.to_string(),
            channel,
            start_time: start_time.max(0.0),
            end_time: end_time.max(start_time.max(0.0)),
            texts: vec![clean.to_string()],
            is_finalized: false,
        };
        self.next_id += 1;
        self.turns.push(new_turn);
        let idx = self.turns.len() - 1;
        self.active_index = Some(idx);
        self.turns.get(idx)
    }

    pub fn finalize_active_turn(&mut self) {
        if let Some(idx) = self.active_index.take() {
            if let Some(active) = self.turns.get_mut(idx) {
                active.is_finalized = true;
            }
        }
    }

    pub fn reset(&mut self) {
        self.turns.clear();
        self.active_index = None;
        self.next_id = 1;
    }

    /// Rename all turns matching `old_name` to `new_name`, preserving their assigned color.
    pub fn rename_speaker(&mut self, old_name: &str, new_name: &str) -> usize {
        let clean_new = new_name.trim();
        if clean_new.is_empty() || old_name == clean_new {
            return 0;
        }
        if let Some(color) = self.speaker_colors.remove(old_name) {
            self.speaker_colors.insert(clean_new.to_string(), color);
        }
        let mut count = 0;
        for turn in &mut self.turns {
            if turn.speaker == old_name {
                turn.speaker = clean_new.to_string();
                count += 1;
            }
        }
        count
    }

    pub fn set_speaker_color(&mut self, speaker: &str, rgb: [u8; 3]) {
        self.speaker_colors.insert(speaker.to_string(), rgb);
    }

    pub fn color_for(&self, speaker: &str, channel: ChannelOrigin) -> [u8; 3] {
        if let Some(&rgb) = self.speaker_colors.get(speaker) {
            return rgb;
        }
        match channel {
            ChannelOrigin::LocalMic => [52, 211, 153],     // Emerald
            ChannelOrigin::RemoteSystem => [251, 191, 36], // Amber
        }
    }

    fn ensure_color(&mut self, speaker: &str, channel: ChannelOrigin) {
        if !self.speaker_colors.contains_key(speaker) {
            let default_rgb = match channel {
                ChannelOrigin::LocalMic => [52, 211, 153],
                ChannelOrigin::RemoteSystem => [251, 191, 36],
            };
            self.speaker_colors.insert(speaker.to_string(), default_rgb);
        }
    }

    /// Returns unique speaker names appearing in the current transcript.
    pub fn unique_speakers(&self) -> Vec<(String, ChannelOrigin)> {
        let mut list: Vec<(String, ChannelOrigin)> = Vec::new();
        for turn in &self.turns {
            if !list.iter().any(|(name, _)| name == &turn.speaker) {
                list.push((turn.speaker.clone(), turn.channel));
            }
        }
        list
    }

    pub fn update_turn_text(&mut self, turn_id: u64, new_text: &str) -> bool {
        if let Some(turn) = self.turns.iter_mut().find(|t| t.id == turn_id) {
            turn.update_text(new_text);
            return true;
        }
        false
    }

    pub fn format_duration(seconds: f64) -> String {
        let total = seconds.max(0.0) as u64;
        let hours = total / 3600;
        let mins = (total % 3600) / 60;
        let secs = total % 60;
        if hours > 0 {
            format!("{hours:02}:{mins:02}:{secs:02}")
        } else {
            format!("{mins:02}:{secs:02}")
        }
    }

    /// Export turns as clean Markdown matching Transcripter's document specification.
    pub fn to_markdown(&self, title: &str, start_dt: DateTime<Local>, duration_sec: f64) -> String {
        let dur_str = Self::format_duration(duration_sec);
        let date_str = start_dt.format("%Y-%m-%d %H:%M:%S");

        let mut lines = vec![
            format!("# {title}"),
            String::new(),
            format!("**Date & Time:** {date_str}  "),
            format!("**Duration:** {dur_str}"),
            String::new(),
            "## Transcript".to_string(),
            String::new(),
        ];

        for turn in &self.turns {
            let ts = Self::format_duration(turn.start_time);
            lines.push(format!("### {} [{}]", turn.speaker, ts));
            lines.push(turn.full_text());
            lines.push(String::new());
        }

        format!("{}\n", lines.join("\n").trim_end())
    }

    /// Export turns as clean Plain Text.
    pub fn to_plain_text(
        &self,
        title: &str,
        start_dt: DateTime<Local>,
        duration_sec: f64,
    ) -> String {
        let dur_str = Self::format_duration(duration_sec);
        let date_str = start_dt.format("%Y-%m-%d %H:%M:%S");
        let underline = "=".repeat(title.chars().count().max(4));

        let mut lines = vec![
            title.to_string(),
            underline,
            format!("Date & Time: {date_str}"),
            format!("Duration: {dur_str}"),
            "-".repeat(40),
            String::new(),
        ];

        for turn in &self.turns {
            let ts = Self::format_duration(turn.start_time);
            lines.push(format!("{} [{}]:", turn.speaker, ts));
            lines.push(turn.full_text());
            lines.push(String::new());
        }

        format!("{}\n", lines.join("\n").trim_end())
    }

    /// Parse an exported Markdown transcript file back into `SpeakerTurn` blocks.
    /// Compatible with both Python (`### Speaker 1 (You)`) and Rust (`### Speaker 1 (You) [00:14]`) formats.
    pub fn load_from_markdown(&mut self, md_content: &str) -> &[SpeakerTurn] {
        self.reset();
        let mut current_speaker: Option<(String, f64)> = None;
        let mut current_lines: Vec<String> = Vec::new();

        let flush_turn = |mgr: &mut SpeakerTurnManager,
                          speaker_info: Option<(String, f64)>,
                          lines: &mut Vec<String>| {
            if let Some((speaker, start_sec)) = speaker_info {
                if !lines.is_empty() {
                    let channel = infer_channel(&speaker);
                    let turn = SpeakerTurn {
                        id: mgr.next_id,
                        speaker,
                        channel,
                        start_time: start_sec,
                        end_time: start_sec,
                        texts: vec![lines.join("\n").trim().to_string()],
                        is_finalized: true,
                    };
                    mgr.next_id += 1;
                    mgr.turns.push(turn);
                    lines.clear();
                }
            }
        };

        for raw_line in md_content.lines() {
            let trimmed = raw_line.trim();
            if let Some(rest) = trimmed.strip_prefix("### ") {
                flush_turn(self, current_speaker.take(), &mut current_lines);
                current_speaker = Some(parse_speaker_header(rest.trim()));
                continue;
            }

            if trimmed.starts_with("# ")
                || trimmed.starts_with("## ")
                || trimmed.starts_with("**")
                || trimmed.is_empty()
            {
                continue;
            }

            if current_speaker.is_some() {
                current_lines.push(trimmed.to_string());
            }
        }

        flush_turn(self, current_speaker.take(), &mut current_lines);
        &self.turns
    }
}

fn infer_channel(speaker: &str) -> ChannelOrigin {
    let lower = speaker.to_lowercase();
    if lower.contains("you") || lower.contains("speaker 1") || lower.contains("mic") {
        ChannelOrigin::LocalMic
    } else {
        ChannelOrigin::RemoteSystem
    }
}

fn parse_speaker_header(header: &str) -> (String, f64) {
    if let Some(open) = header.rfind('[') {
        if header.ends_with(']') && open > 0 {
            let ts_str = &header[open + 1..header.len() - 1].trim();
            if let Some(secs) = parse_mm_ss(ts_str) {
                return (header[..open].trim().to_string(), secs);
            }
        }
    }
    (header.to_string(), 0.0)
}

fn parse_mm_ss(s: &str) -> Option<f64> {
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        2 => {
            let m: u64 = parts[0].parse().ok()?;
            let sec: u64 = parts[1].parse().ok()?;
            Some((m * 60 + sec) as f64)
        }
        3 => {
            let h: u64 = parts[0].parse().ok()?;
            let m: u64 = parts[1].parse().ok()?;
            let sec: u64 = parts[2].parse().ok()?;
            Some((h * 3600 + m * 60 + sec) as f64)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn same_speaker_merges_across_short_pauses() {
        let mut mgr = SpeakerTurnManager::new(7.0);
        mgr.add_segment(
            "Speaker 1 (You)",
            ChannelOrigin::LocalMic,
            "Hari ini kita membahas OOP.",
            0.0,
            3.2,
        );
        mgr.add_segment(
            "Speaker 1 (You)",
            ChannelOrigin::LocalMic,
            "Pertama kita akan membahas class.",
            4.5,
            7.8,
        );
        mgr.add_segment(
            "Speaker 1 (You)",
            ChannelOrigin::LocalMic,
            "Class merupakan blueprint.",
            8.5,
            11.2,
        );

        assert_eq!(mgr.turns.len(), 1);
        assert_eq!(mgr.turns[0].speaker, "Speaker 1 (You)");
        assert_eq!(
            mgr.turns[0].full_text(),
            "Hari ini kita membahas OOP. Pertama kita akan membahas class. Class merupakan blueprint."
        );
    }

    #[test]
    fn long_pause_above_timeout_starts_new_turn() {
        let mut mgr = SpeakerTurnManager::new(7.0);
        mgr.add_segment("Speaker 1 (You)", ChannelOrigin::LocalMic, "Kalimat satu.", 0.0, 2.0);
        mgr.add_segment("Speaker 1 (You)", ChannelOrigin::LocalMic, "Kalimat dua.", 15.0, 17.0);

        assert_eq!(mgr.turns.len(), 2);
        assert!(mgr.turns[0].is_finalized);
    }

    #[test]
    fn speaker_change_creates_new_turn_block() {
        let mut mgr = SpeakerTurnManager::new(7.0);
        mgr.add_segment("Speaker 1 (You)", ChannelOrigin::LocalMic, "Halo semuanya.", 0.0, 2.0);
        mgr.add_segment("Speaker 2 (Remote)", ChannelOrigin::RemoteSystem, "Halo juga Pak.", 3.0, 5.0);
        mgr.add_segment("Speaker 1 (You)", ChannelOrigin::LocalMic, "Baik, mari kita mulai.", 6.0, 8.0);

        assert_eq!(mgr.turns.len(), 3);
        assert_eq!(mgr.turns[0].speaker, "Speaker 1 (You)");
        assert_eq!(mgr.turns[1].speaker, "Speaker 2 (Remote)");
        assert_eq!(mgr.turns[2].speaker, "Speaker 1 (You)");
    }

    #[test]
    fn speaker_rename_and_color_mapping_work() {
        let mut mgr = SpeakerTurnManager::new(7.0);
        mgr.add_segment("Speaker 1 (You)", ChannelOrigin::LocalMic, "Test 1", 0.0, 1.0);
        mgr.add_segment("Speaker 2 (Remote)", ChannelOrigin::RemoteSystem, "Test 2", 2.0, 3.0);

        mgr.set_speaker_color("Speaker 2 (Remote)", [96, 165, 250]);
        let changed = mgr.rename_speaker("Speaker 2 (Remote)", "Budi (PM)");
        assert_eq!(changed, 1);
        assert_eq!(mgr.turns[1].speaker, "Budi (PM)");
        assert_eq!(
            mgr.color_for("Budi (PM)", ChannelOrigin::RemoteSystem),
            [96, 165, 250]
        );
    }

    #[test]
    fn markdown_and_txt_export_and_reload_round_trip() {
        let mut mgr = SpeakerTurnManager::new(7.0);
        mgr.add_segment("Speaker 1 (You)", ChannelOrigin::LocalMic, "Hari ini kita bahas Rust.", 14.0, 18.0);
        mgr.add_segment("Speaker 2 (Remote)", ChannelOrigin::RemoteSystem, "Apakah ada benchmark?", 20.0, 24.0);

        let dt = Local.with_ymd_and_hms(2026, 9, 3, 14, 0, 0).unwrap();
        let md = mgr.to_markdown("Dasar Rust", dt, 360.0);
        assert!(md.contains("# Dasar Rust"));
        assert!(md.contains("**Date & Time:** 2026-09-03 14:00:00"));
        assert!(md.contains("**Duration:** 06:00"));
        assert!(md.contains("### Speaker 1 (You) [00:14]"));
        assert!(md.contains("### Speaker 2 (Remote) [00:20]"));

        let txt = mgr.to_plain_text("Dasar Rust", dt, 360.0);
        assert!(txt.contains("Dasar Rust"));
        assert!(txt.contains("Speaker 1 (You) [00:14]:"));
        assert!(txt.contains("Apakah ada benchmark?"));

        let mut mgr2 = SpeakerTurnManager::default();
        mgr2.load_from_markdown(&md);
        assert_eq!(mgr2.turns.len(), 2);
        assert_eq!(mgr2.turns[0].speaker, "Speaker 1 (You)");
        assert!((mgr2.turns[0].start_time - 14.0).abs() < 1e-6);
        assert_eq!(mgr2.turns[1].full_text(), "Apakah ada benchmark?");
    }
}

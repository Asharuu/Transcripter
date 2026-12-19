//! Background Meeting Detector:
//! Combines `sysinfo` process detection (Zoom, Microsoft Teams, Discord, Webex)
//! with Win32 visible desktop window title inspection (Google Meet in browsers,
//! Microsoft Teams, Zoom, Webex, Discord voice channels).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use sysinfo::{ProcessesToUpdate, System};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedMeeting {
    pub app_type: String,
    pub title: String,
}

impl DetectedMeeting {
    pub fn key(&self) -> String {
        format!("{}::{}", self.app_type, self.title)
    }
}

/// Strip common browser suffix from a window title (e.g. ` - Google Chrome`, ` | Microsoft Edge`).
fn strip_browser_suffix(input: &str) -> String {
    let browsers = [
        "google chrome",
        "microsoft\u{200b} edge",
        "microsoft edge",
        "brave",
        "mozilla firefox",
        "firefox",
        "opera",
        "vivaldi",
        "arc",
    ];
    let mut s = input.trim().to_string();
    for sep in [" - ", " – ", " — ", " | "] {
        if let Some(pos) = s.rfind(sep) {
            let tail = s[pos + sep.len()..].trim().to_lowercase();
            if browsers.iter().any(|b| tail == *b || tail.ends_with(b)) {
                s = s[..pos].trim().to_string();
                break;
            }
        }
    }
    s
}

/// Parse a desktop window title and return a `DetectedMeeting` if it represents an active call.
pub fn parse_meeting_title(title: &str) -> Option<DetectedMeeting> {
    let raw = title.trim();
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_lowercase();

    // 1. Google Meet: "Meet - abc-defg-hij - Google Chrome" or "Meet: Weekly Sync | Microsoft Edge"
    for prefix in ["meet - ", "meet – ", "meet — ", "meet: "] {
        if lower.starts_with(prefix) {
            let rest = &raw[prefix.len()..];
            let clean = strip_browser_suffix(rest);
            let final_title = if clean.is_empty() {
                "Google Meet".to_string()
            } else {
                clean
            };
            return Some(DetectedMeeting {
                app_type: "Google Meet".to_string(),
                title: final_title,
            });
        }
    }

    if lower.contains("meet.google.com")
        || (lower.contains("google meet") && !lower.contains("search"))
    {
        let mut clean = strip_browser_suffix(raw);
        for sep in [" - ", " – ", " — ", " | "] {
            if let Some(pos) = clean.rfind(sep) {
                if clean[pos + sep.len()..].trim().eq_ignore_ascii_case("google meet") {
                    clean = clean[..pos].trim().to_string();
                    break;
                }
            }
        }
        return Some(DetectedMeeting {
            app_type: "Google Meet".to_string(),
            title: if clean.is_empty() {
                "Google Meet".to_string()
            } else {
                clean
            },
        });
    }

    // 2. Microsoft Teams
    if lower.contains("microsoft teams") {
        let mut clean = raw.to_string();
        for sep in [" - ", " – ", " — ", " | "] {
            if let Some(pos) = lower.find(&format!("{sep}microsoft teams")) {
                clean = raw[..pos].trim().to_string();
                break;
            }
        }
        let clean_lower = clean.to_lowercase();
        let final_title = if clean_lower.is_empty() || clean_lower == "meeting" || clean_lower == "call" {
            "Teams Meeting".to_string()
        } else {
            clean
        };
        return Some(DetectedMeeting {
            app_type: "Microsoft Teams".to_string(),
            title: final_title,
        });
    }
    if lower.contains("teams meeting") {
        return Some(DetectedMeeting {
            app_type: "Microsoft Teams".to_string(),
            title: "Teams Meeting".to_string(),
        });
    }

    // 3. Zoom
    for prefix in ["zoom meeting", "zoom workplace", "zoom webinar"] {
        if lower.contains(prefix) {
            let mut clean = raw.to_string();
            if lower.starts_with(prefix) {
                clean = raw[prefix.len()..]
                    .trim_start_matches(|c: char| matches!(c, ' ' | '-' | '–' | '—' | ':'))
                    .trim()
                    .to_string();
            }
            return Some(DetectedMeeting {
                app_type: "Zoom".to_string(),
                title: if clean.is_empty() {
                    "Zoom Meeting".to_string()
                } else {
                    clean
                },
            });
        }
    }

    // 4. Cisco Webex
    if lower.contains("webex") {
        let mut clean = raw.to_string();
        for sep in [" - ", " – ", " — ", " | "] {
            if let Some(pos) = lower.rfind(sep) {
                if lower[pos + sep.len()..].contains("webex") {
                    clean = raw[..pos].trim().to_string();
                    break;
                }
            }
        }
        return Some(DetectedMeeting {
            app_type: "Webex".to_string(),
            title: if clean.is_empty() {
                "Webex Meeting".to_string()
            } else {
                clean
            },
        });
    }

    // 5. Discord voice / call window
    if lower.contains("discord") && (lower.contains("voice") || lower.contains("call") || lower.contains("stage")) {
        let clean = raw
            .trim_end_matches(" - Discord")
            .trim_end_matches(" | Discord")
            .trim()
            .to_string();
        return Some(DetectedMeeting {
            app_type: "Discord".to_string(),
            title: if clean.is_empty() {
                "Discord Voice".to_string()
            } else {
                clean
            },
        });
    }

    None
}

/// Match a running OS process name (case-insensitive) to a known meeting app.
pub fn parse_meeting_process_name(process_name: &str) -> Option<DetectedMeeting> {
    let lower = process_name.trim().to_lowercase();
    match lower.as_str() {
        "zoom.exe" | "cpthost.exe" => Some(DetectedMeeting {
            app_type: "Zoom".to_string(),
            title: "Zoom Active Process".to_string(),
        }),
        "ms-teams.exe" | "teams.exe" => Some(DetectedMeeting {
            app_type: "Microsoft Teams".to_string(),
            title: "Microsoft Teams".to_string(),
        }),
        "ciscocollabhost.exe" | "webexhost.exe" | "atmgr.exe" => Some(DetectedMeeting {
            app_type: "Webex".to_string(),
            title: "Webex Meeting".to_string(),
        }),
        "discord.exe" => Some(DetectedMeeting {
            app_type: "Discord".to_string(),
            title: "Discord".to_string(),
        }),
        _ => None,
    }
}

/// Retrieve visible top-level desktop window titles on Windows via `EnumWindows`.
#[cfg(windows)]
pub fn get_desktop_window_titles() -> Vec<String> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, IsWindowVisible,
    };

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            if IsWindowVisible(hwnd) != 0 {
                let len = GetWindowTextLengthW(hwnd);
                if len > 0 {
                    let mut buf = vec![0u16; (len as usize) + 1];
                    let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
                    if copied > 0 {
                        let text = String::from_utf16_lossy(&buf[..copied as usize])
                            .trim()
                            .to_string();
                        if !text.is_empty() {
                            let titles = &mut *(lparam as *mut Vec<String>);
                            titles.push(text);
                        }
                    }
                }
            }
        }
        1 // TRUE: continue enumeration
    }

    let mut titles: Vec<String> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_cb), (&mut titles as *mut Vec<String>) as LPARAM);
    }
    titles
}

#[cfg(not(windows))]
pub fn get_desktop_window_titles() -> Vec<String> {
    Vec::new()
}

/// Stateful meeting monitor tracking active calls and 30-minute user dismissals.
pub struct MeetingDetector {
    enabled: bool,
    is_recording: bool,
    snooze_duration: Duration,
    active_meetings: HashMap<String, DetectedMeeting>,
    dismissed: HashMap<String, Instant>,
    sys: System,
}

impl Default for MeetingDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl MeetingDetector {
    pub fn new() -> Self {
        Self {
            enabled: true,
            is_recording: false,
            snooze_duration: Duration::from_secs(1800),
            active_meetings: HashMap::new(),
            dismissed: HashMap::new(),
            sys: System::new(),
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.active_meetings.clear();
        }
    }

    pub fn set_recording_active(&mut self, recording: bool) {
        self.is_recording = recording;
    }

    pub fn dismiss_meeting(&mut self, meeting: &DetectedMeeting) {
        self.dismissed.insert(meeting.key(), Instant::now());
    }

    pub fn mark_recorded(&mut self, meeting: &DetectedMeeting) {
        self.dismissed.insert(meeting.key(), Instant::now());
    }

    /// Scan current Windows desktop titles + `sysinfo` processes and return newly detected meetings.
    pub fn scan_system(&mut self) -> Vec<DetectedMeeting> {
        if !self.enabled || self.is_recording {
            return Vec::new();
        }

        let titles = get_desktop_window_titles();
        self.sys.refresh_processes(ProcessesToUpdate::All, true);
        let proc_names: Vec<String> = self
            .sys
            .processes()
            .values()
            .map(|p| p.name().to_string_lossy().into_owned())
            .collect();

        self.evaluate_snapshot(&titles, &proc_names)
    }

    /// Pure deterministic evaluation helper (used by both live scanner and unit tests).
    pub fn evaluate_snapshot(
        &mut self,
        window_titles: &[String],
        process_names: &[String],
    ) -> Vec<DetectedMeeting> {
        if !self.enabled || self.is_recording {
            return Vec::new();
        }

        let mut candidates: Vec<DetectedMeeting> = Vec::new();
        let mut detected_app_types: HashSet<String> = HashSet::new();

        // 1. High-precision window title matches first (provides real meeting room titles)
        for title in window_titles {
            if let Some(m) = parse_meeting_title(title) {
                detected_app_types.insert(m.app_type.clone());
                candidates.push(m);
            }
        }

        // 2. Fallback to `sysinfo` process matches for native call apps (only if window title didn't already capture them)
        // Note: Only alert on dedicated meeting executables (Zoom / Webex) when no specific window matched,
        // avoiding false alarms from background idle Teams/Discord tray daemons unless a call window is open.
        for proc_name in process_names {
            if let Some(m) = parse_meeting_process_name(proc_name) {
                if (m.app_type == "Zoom" || m.app_type == "Webex")
                    && !detected_app_types.contains(&m.app_type)
                {
                    detected_app_types.insert(m.app_type.clone());
                    candidates.push(m);
                }
            }
        }

        let mut current_keys: HashSet<String> = HashSet::new();
        let mut newly_detected: Vec<DetectedMeeting> = Vec::new();
        let now = Instant::now();

        for meeting in candidates {
            let key = meeting.key();
            current_keys.insert(key.clone());

            if let Some(&dismissed_at) = self.dismissed.get(&key) {
                if now.duration_since(dismissed_at) < self.snooze_duration {
                    continue;
                }
            }

            if !self.active_meetings.contains_key(&key) {
                self.active_meetings.insert(key, meeting.clone());
                newly_detected.push(meeting);
            }
        }

        // Remove meetings whose windows/processes closed and clear their snooze
        let closed: Vec<String> = self
            .active_meetings
            .keys()
            .filter(|k| !current_keys.contains(*k))
            .cloned()
            .collect();
        for k in closed {
            self.active_meetings.remove(&k);
            self.dismissed.remove(&k);
        }

        newly_detected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_google_meet_titles() {
        let cases = [
            ("Meet - abc-defg-hij - Google Chrome", "Google Meet", "abc-defg-hij"),
            ("Meet: Weekly Standup | Microsoft Edge", "Google Meet", "Weekly Standup"),
            ("Meet - Sprint Retro - Brave", "Google Meet", "Sprint Retro"),
            (
                "https://meet.google.com/xyz-123 - Google Chrome",
                "Google Meet",
                "https://meet.google.com/xyz-123",
            ),
        ];
        for (raw, app, expected_title) in cases {
            let m = parse_meeting_title(raw).unwrap_or_else(|| panic!("Failed on: {raw}"));
            assert_eq!(m.app_type, app);
            assert_eq!(m.title, expected_title);
        }
    }

    #[test]
    fn parses_teams_zoom_webex_discord() {
        let m = parse_meeting_title("Weekly Standup | Microsoft Teams").unwrap();
        assert_eq!(m.app_type, "Microsoft Teams");
        assert_eq!(m.title, "Weekly Standup");

        let m = parse_meeting_title("Meeting | Microsoft Teams").unwrap();
        assert_eq!(m.title, "Teams Meeting");

        let m = parse_meeting_title("Zoom Meeting - Product Design").unwrap();
        assert_eq!(m.app_type, "Zoom");
        assert_eq!(m.title, "Product Design");

        let m = parse_meeting_title("Design Sync - Cisco Webex Meetings").unwrap();
        assert_eq!(m.app_type, "Webex");
        assert_eq!(m.title, "Design Sync");

        let m = parse_meeting_title("Dev Voice Call - Discord").unwrap();
        assert_eq!(m.app_type, "Discord");
    }

    #[test]
    fn ignores_normal_desktop_windows() {
        let normal = [
            "Transcripter — Real-time Desktop Transcription",
            "Asharuu/Transcripter - Microsoft Edge",
            "Steam",
            "WhatsApp",
            "Windows PowerShell",
            "Google Search - meet people in town",
        ];
        for title in normal {
            assert!(
                parse_meeting_title(title).is_none(),
                "Should ignore: {title}"
            );
        }
    }

    #[test]
    fn parses_meeting_processes_and_respects_snooze_and_recording_state() {
        assert_eq!(
            parse_meeting_process_name("Zoom.exe").unwrap().app_type,
            "Zoom"
        );
        assert_eq!(
            parse_meeting_process_name("ms-teams.exe").unwrap().app_type,
            "Microsoft Teams"
        );
        assert!(parse_meeting_process_name("notepad.exe").is_none());

        let mut detector = MeetingDetector::new();
        let titles = vec!["Meet - Weekly Sync - Google Chrome".to_string()];
        let procs: Vec<String> = vec![];

        let first = detector.evaluate_snapshot(&titles, &procs);
        assert_eq!(first.len(), 1);

        // Already active -> should not re-emit
        let second = detector.evaluate_snapshot(&titles, &procs);
        assert!(second.is_empty());

        // Dismissed -> stays quiet even if re-seen after close/reopen? Wait: closing clears snooze!
        detector.dismiss_meeting(&first[0]);
        let while_open = detector.evaluate_snapshot(&titles, &procs);
        assert!(while_open.is_empty());

        // Recording active suppresses detection
        detector.set_recording_active(true);
        let while_rec = detector.evaluate_snapshot(&["Zoom Meeting - Sync".to_string()], &[]);
        assert!(while_rec.is_empty());
    }
}

//! Secure Gemini API key storage using Windows Credential Manager (DPAPI)
//! with `.env` file and `GEMINI_API_KEY` environment variable fallbacks.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

pub const CRED_TARGET_PRIMARY: &str = "TranscripterApp";
pub const CRED_TARGET_LEGACY_KEYRING: &str = "gemini_api_key@TranscripterApp";
pub const CRED_USERNAME: &str = "gemini_api_key";

/// Parse `.env`-style key=value pairs safely (ignoring comments and blank lines).
pub fn parse_dotenv_content(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim();
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            if key.is_empty() {
                continue;
            }
            let mut val = v.trim();
            if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
                || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
            {
                val = &val[1..val.len() - 1];
            }
            map.insert(key.to_string(), val.to_string());
        }
    }
    map
}

/// Read `GEMINI_API_KEY` from a specific `.env` file if present and non-empty.
pub fn read_api_key_from_dotenv(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    let map = parse_dotenv_content(&content);
    map.get("GEMINI_API_KEY")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(windows)]
mod win_cred {
    use super::{CRED_TARGET_LEGACY_KEYRING, CRED_TARGET_PRIMARY, CRED_USERNAME};
    use std::ptr;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
    };

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn decode_credential_blob(bytes: &[u8]) -> Option<String> {
        if bytes.is_empty() {
            return None;
        }
        // Windows Credential Manager & Python keyring store passwords as UTF-16LE bytes.
        // Detect UTF-16LE vs UTF-8 gracefully.
        if bytes.len() % 2 == 0 {
            let u16s: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let looks_utf16 = u16s.iter().all(|&c| c == 0 || (0x20..=0x7E).contains(&c))
                && bytes.iter().skip(1).step_by(2).any(|&b| b == 0);
            if looks_utf16 {
                let s = String::from_utf16_lossy(&u16s)
                    .trim_end_matches('\0')
                    .trim()
                    .to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
        let s = String::from_utf8_lossy(bytes)
            .trim_end_matches('\0')
            .trim()
            .to_string();
        if s.is_empty() { None } else { Some(s) }
    }

    fn read_target(target: &str) -> Option<String> {
        let wide_target = to_wide_null(target);
        let mut cred_ptr: *mut CREDENTIALW = ptr::null_mut();
        let ok = unsafe { CredReadW(wide_target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) };
        if ok == 0 || cred_ptr.is_null() {
            return None;
        }
        let result = unsafe {
            let cred = &*cred_ptr;
            if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                None
            } else {
                let slice =
                    std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize);
                decode_credential_blob(slice)
            }
        };
        unsafe {
            CredFree(cred_ptr as *const _);
        }
        result
    }

    pub fn get_stored_key() -> Option<String> {
        read_target(CRED_TARGET_PRIMARY).or_else(|| read_target(CRED_TARGET_LEGACY_KEYRING))
    }

    pub fn save_stored_key(api_key: &str) -> Result<(), String> {
        let clean = api_key.trim();
        if clean.is_empty() {
            return Err("API key cannot be empty.".to_string());
        }
        let mut wide_target = to_wide_null(CRED_TARGET_PRIMARY);
        let mut wide_user = to_wide_null(CRED_USERNAME);
        // Store as UTF-16LE bytes (native Windows Credential Manager format)
        let mut blob: Vec<u8> = clean
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();

        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: wide_target.as_mut_ptr(),
            Comment: ptr::null_mut(),
            LastWritten: FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            },
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: ptr::null_mut(),
            TargetAlias: ptr::null_mut(),
            UserName: wide_user.as_mut_ptr(),
        };

        let ok = unsafe { CredWriteW(&cred, 0) };
        if ok == 0 {
            Err("Failed to write API key to Windows Credential Manager.".to_string())
        } else {
            Ok(())
        }
    }

    pub fn delete_stored_key() -> Result<(), String> {
        for target in [CRED_TARGET_PRIMARY, CRED_TARGET_LEGACY_KEYRING] {
            let wide_target = to_wide_null(target);
            unsafe {
                let _ = CredDeleteW(wide_target.as_ptr(), CRED_TYPE_GENERIC, 0);
            }
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod win_cred {
    pub fn get_stored_key() -> Option<String> {
        None
    }
    pub fn save_stored_key(_api_key: &str) -> Result<(), String> {
        Err("Windows Credential Manager is only available on Windows.".to_string())
    }
    pub fn delete_stored_key() -> Result<(), String> {
        Ok(())
    }
}

pub struct CredentialManager;

impl CredentialManager {
    /// Retrieve the Gemini API key in priority order:
    /// 1. Windows Credential Manager (DPAPI encrypted)
    /// 2. `GEMINI_API_KEY` process environment variable
    /// 3. `.env` file in current working directory or alongside executable
    pub fn get_api_key() -> Option<String> {
        if let Some(key) = win_cred::get_stored_key() {
            return Some(key);
        }

        if let Ok(env_key) = std::env::var("GEMINI_API_KEY") {
            let trimmed = env_key.trim().to_string();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }

        // Check `.env` in CWD
        if let Ok(cwd) = std::env::current_dir() {
            if let Some(key) = read_api_key_from_dotenv(&cwd.join(".env")) {
                return Some(key);
            }
        }

        // Check `.env` beside executable
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                if let Some(key) = read_api_key_from_dotenv(&dir.join(".env")) {
                    return Some(key);
                }
            }
        }

        None
    }

    pub fn save_api_key(api_key: &str) -> Result<(), String> {
        win_cred::save_stored_key(api_key)
    }

    pub fn delete_api_key() -> Result<(), String> {
        win_cred::delete_stored_key()
    }

    pub fn has_api_key() -> bool {
        Self::get_api_key().is_some_and(|k| k.len() > 5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotenv_parses_quoted_and_unquoted_keys() {
        let sample = r#"
            # Comment line
            GEMINI_API_KEY="AIzaSyTestKey123456"
            AUDIO_SAMPLE_RATE=16000
            export OTHER='quoted_val'
        "#;
        let parsed = parse_dotenv_content(sample);
        assert_eq!(
            parsed.get("GEMINI_API_KEY").map(String::as_str),
            Some("AIzaSyTestKey123456")
        );
        assert_eq!(
            parsed.get("AUDIO_SAMPLE_RATE").map(String::as_str),
            Some("16000")
        );
        assert_eq!(parsed.get("OTHER").map(String::as_str), Some("quoted_val"));
    }

    #[test]
    fn dotenv_file_reader_returns_none_for_empty_key() {
        let tmp = std::env::temp_dir().join(format!(
            "transcripter_env_test_{}.env",
            uuid::Uuid::new_v4()
        ));
        fs::write(&tmp, "GEMINI_API_KEY=\n").unwrap();
        assert_eq!(read_api_key_from_dotenv(&tmp), None);

        fs::write(&tmp, "GEMINI_API_KEY=AIzaSySampleValue99\n").unwrap();
        assert_eq!(
            read_api_key_from_dotenv(&tmp).as_deref(),
            Some("AIzaSySampleValue99")
        );
        let _ = fs::remove_file(&tmp);
    }
}

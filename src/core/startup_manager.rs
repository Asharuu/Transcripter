//! Windows Startup Registry integration (`winreg`), AppUserModelID registration,
//! and Desktop / Start Menu shortcut creation.

use std::path::PathBuf;

pub const APP_NAME: &str = "Transcripter";
pub const APP_USER_MODEL_ID: &str = "Asharuu.Transcripter.Desktop.1.0";

#[cfg(windows)]
const RUN_REG_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const STARTUP_APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// Set the Windows AppUserModelID for proper Taskbar icon grouping.
pub fn set_process_app_user_model_id() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
        let wide: Vec<u16> = APP_USER_MODEL_ID
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let _ = SetCurrentProcessExplicitAppUserModelID(wide.as_ptr());
        }
    }
}

/// Checks if Transcripter is enabled in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
/// and not disabled in `StartupApproved\Run`.
pub fn is_startup_enabled() -> bool {
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let Ok(run_key) = hkcu.open_subkey_with_flags(RUN_REG_KEY, KEY_READ) else {
            return false;
        };
        let Ok(_val): Result<String, _> = run_key.get_value(APP_NAME) else {
            return false;
        };

        if let Ok(appr_key) = hkcu.open_subkey_with_flags(STARTUP_APPROVED_KEY, KEY_READ) {
            if let Ok(raw) = appr_key.get_raw_value(APP_NAME) {
                if let Some(&first_byte) = raw.bytes.first() {
                    if (first_byte & 0x01) != 0 || first_byte == 0x03 {
                        return false;
                    }
                }
            }
        }
        true
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Formats the Windows Run registry command string for a given executable path.
pub fn format_startup_command(exe_path: &std::path::Path, start_minimized: bool) -> String {
    if start_minimized {
        format!("\"{}\" --startup", exe_path.display())
    } else {
        format!("\"{}\"", exe_path.display())
    }
}

/// Enables or disables Transcripter in Windows Startup Apps via `winreg`.
pub fn set_startup_enabled(enabled: bool, start_minimized: bool) -> Result<String, String> {
    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_BINARY};
        use winreg::{RegKey, RegValue};

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (run_key, _) = hkcu
            .create_subkey_with_flags(RUN_REG_KEY, KEY_READ | KEY_SET_VALUE)
            .map_err(|e| format!("Failed to open Windows Run registry key: {e}"))?;

        if enabled {
            let exe_path = std::env::current_exe()
                .map_err(|e| format!("Failed to resolve executable path: {e}"))?;
            let cmd = format_startup_command(&exe_path, start_minimized);
            run_key
                .set_value(APP_NAME, &cmd)
                .map_err(|e| format!("Failed to register startup entry: {e}"))?;

            // Re-enable in StartupApproved if previously disabled in Windows Settings
            if let Ok((appr_key, _)) =
                hkcu.create_subkey_with_flags(STARTUP_APPROVED_KEY, KEY_READ | KEY_SET_VALUE)
            {
                let val = RegValue {
                    vtype: REG_BINARY,
                    bytes: vec![0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                };
                let _ = appr_key.set_raw_value(APP_NAME, &val);
            }

            let _ = register_app_user_model_id_registry();
            Ok("Transcripter added to Windows Startup Apps.".to_string())
        } else {
            let _ = run_key.delete_value(APP_NAME);
            Ok("Transcripter removed from Windows Startup Apps.".to_string())
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, start_minimized);
        Err("Windows Startup integration is only available on Windows.".to_string())
    }
}

/// Registers AppUserModelID display metadata in `HKCU\Software\Classes`.
pub fn register_app_user_model_id_registry() -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::SHChangeNotify;
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;

        let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("Transcripter.exe"));
        let icon_str = find_icon_path(&exe_path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("{},0", exe_path.display()));

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let aumid_path = format!(r"Software\Classes\AppUserModelId\{APP_USER_MODEL_ID}");
        if let Ok((k, _)) = hkcu.create_subkey(&aumid_path) {
            let _ = k.set_value("DisplayName", &APP_NAME);
            let _ = k.set_value("IconUri", &icon_str);
            let _ = k.set_value("IconBackgroundColor", &"0");
        }

        let app_key = r"Software\Classes\Applications\Transcripter.exe";
        if let Ok((k, _)) = hkcu.create_subkey(app_key) {
            let _ = k.set_value("FriendlyAppName", &APP_NAME);
        }
        if let Ok((k, _)) = hkcu.create_subkey(format!(r"{app_key}\DefaultIcon")) {
            let _ = k.set_value("", &format!("{},0", exe_path.display()));
        }

        unsafe {
            SHChangeNotify(0x0800_0000, 0x0000, std::ptr::null(), std::ptr::null());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

fn find_icon_path(exe_path: &std::path::Path) -> Option<PathBuf> {
    if let Some(dir) = exe_path.parent() {
        let candidate = dir.join("assets").join("icon.ico");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

/// Creates a Windows Desktop or Start Menu shortcut pointing to the running `Transcripter.exe`.
pub fn create_shortcut(start_menu: bool) -> Result<String, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        let exe_path = std::env::current_exe()
            .map_err(|e| format!("Failed to resolve executable path: {e}"))?;
        let work_dir = exe_path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let icon_loc = find_icon_path(&exe_path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("{},0", exe_path.display()));

        let folder_enum = if start_menu { "Programs" } else { "Desktop" };
        let exe_escaped = exe_path.to_string_lossy().replace('\'', "''");
        let work_escaped = work_dir.replace('\'', "''");
        let icon_escaped = icon_loc.replace('\'', "''");

        let ps_script = format!(
            "$ws = New-Object -ComObject WScript.Shell; \
             $dir = [Environment]::GetFolderPath([Environment+SpecialFolder]::{folder_enum}); \
             $lnk = Join-Path $dir 'Transcripter.lnk'; \
             $sc = $ws.CreateShortcut($lnk); \
             $sc.TargetPath = '{exe_escaped}'; \
             $sc.WorkingDirectory = '{work_escaped}'; \
             $sc.IconLocation = '{icon_escaped}'; \
             $sc.Description = 'Transcripter - Real-time AI Audio & Meeting Transcription'; \
             $sc.Save(); \
             Write-Output $lnk"
        );

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let output = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &ps_script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed to run PowerShell: {e}"))?;

        if output.status.success() {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let _ = register_app_user_model_id_registry();
            Ok(path)
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }
    #[cfg(not(windows))]
    {
        let _ = start_menu;
        Err("Shortcuts are only supported on Windows.".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn startup_command_formatting() {
        let exe = Path::new(r"D:\Proyek\Transcripter\Transcripter.exe");
        assert_eq!(
            format_startup_command(exe, true),
            "\"D:\\Proyek\\Transcripter\\Transcripter.exe\" --startup"
        );
        assert_eq!(
            format_startup_command(exe, false),
            "\"D:\\Proyek\\Transcripter\\Transcripter.exe\""
        );
    }
}

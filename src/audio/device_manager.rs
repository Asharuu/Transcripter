//! Audio Device Manager: Enumerates Windows WASAPI Render (Loopback) and Capture (Microphone) endpoints.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub channels: u16,
    pub sample_rate: u32,
    pub is_loopback: bool,
    pub is_default: bool,
}

impl AudioDeviceInfo {
    pub fn display_label(&self) -> String {
        if self.is_default {
            format!("{} (Default)", self.name)
        } else {
            self.name.clone()
        }
    }
}

#[cfg(windows)]
pub fn list_loopback_devices() -> Vec<AudioDeviceInfo> {
    enumerate_direction(wasapi::Direction::Render, true)
}

#[cfg(windows)]
pub fn list_microphone_devices() -> Vec<AudioDeviceInfo> {
    enumerate_direction(wasapi::Direction::Capture, false)
}

#[cfg(windows)]
fn enumerate_direction(direction: wasapi::Direction, is_loopback: bool) -> Vec<AudioDeviceInfo> {
    use wasapi::{DeviceCollection, get_default_device, initialize_mta};

    let _ = initialize_mta();
    let default_id = get_default_device(&direction)
        .ok()
        .and_then(|d| d.get_id().ok());

    let Ok(collection) = DeviceCollection::new(&direction) else {
        return Vec::new();
    };

    let mut devices = Vec::new();
    for dev_res in &collection {
        let Ok(dev) = dev_res else {
            continue;
        };
        let Ok(id) = dev.get_id() else {
            continue;
        };
        let name = dev
            .get_friendlyname()
            .unwrap_or_else(|_| "Unknown Audio Device".to_string());

        let (channels, sample_rate) = dev
            .get_iaudioclient()
            .ok()
            .and_then(|client| client.get_mixformat().ok())
            .map(|fmt| (fmt.get_nchannels(), fmt.get_samplespersec()))
            .unwrap_or((2, 48_000));

        let is_default = default_id.as_deref() == Some(id.as_str());
        devices.push(AudioDeviceInfo {
            id,
            name,
            channels,
            sample_rate,
            is_loopback,
            is_default,
        });
    }

    // Put default device first for nicer dropdown UX
    devices.sort_by(|a, b| b.is_default.cmp(&a.is_default).then(a.name.cmp(&b.name)));
    devices
}

#[cfg(not(windows))]
pub fn list_loopback_devices() -> Vec<AudioDeviceInfo> {
    Vec::new()
}

#[cfg(not(windows))]
pub fn list_microphone_devices() -> Vec<AudioDeviceInfo> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_display_label_marks_default() {
        let dev = AudioDeviceInfo {
            id: "dev-1".to_string(),
            name: "Speakers (Realtek)".to_string(),
            channels: 2,
            sample_rate: 48_000,
            is_loopback: true,
            is_default: true,
        };
        assert_eq!(dev.display_label(), "Speakers (Realtek) (Default)");
    }

    #[test]
    fn wasapi_enumeration_runs_without_panic() {
        // Safe hardware probe: succeeds even on headless machines (may return 0 or N endpoints)
        let _loopbacks = list_loopback_devices();
        let _mics = list_microphone_devices();
    }
}

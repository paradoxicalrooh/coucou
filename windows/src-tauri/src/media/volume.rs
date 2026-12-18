// System master volume via Windows Core Audio (`IAudioEndpointVolume`).

pub fn clamp_percent(v: i32) -> i32 {
    v.clamp(0, 100)
}

#[cfg(target_os = "windows")]
mod os {
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{eMultimedia, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    fn endpoint() -> Option<IAudioEndpointVolume> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
            device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
        }
    }

    pub fn get() -> Option<i32> {
        let ep = endpoint()?;
        let scalar = unsafe { ep.GetMasterVolumeLevelScalar().ok()? };
        Some((scalar * 100.0).round().clamp(0.0, 100.0) as i32)
    }

    pub fn set(percent: i32) -> Option<i32> {
        let ep = endpoint()?;
        let clamped = super::clamp_percent(percent);
        let scalar = (clamped as f32 / 100.0).clamp(0.0, 1.0);
        unsafe { ep.SetMasterVolumeLevelScalar(scalar, std::ptr::null()).ok()? };
        Some(clamped)
    }
}

#[cfg(not(target_os = "windows"))]
mod os {
    pub fn get() -> Option<i32> {
        None
    }

    pub fn set(_percent: i32) -> Option<i32> {
        None
    }
}

#[tauri::command]
pub fn get_system_volume() -> Option<i32> {
    os::get()
}

#[tauri::command]
pub fn set_system_volume(percent: i32) -> Option<i32> {
    os::set(percent)
}

#[tauri::command]
pub fn adjust_system_volume(delta_percent: i32) -> Option<i32> {
    let cur = os::get()?;
    os::set(clamp_percent(cur.saturating_add(delta_percent)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_percent_clamps_to_zero_through_hundred() {
        assert_eq!(clamp_percent(-10), 0);
        assert_eq!(clamp_percent(0), 0);
        assert_eq!(clamp_percent(42), 42);
        assert_eq!(clamp_percent(150), 100);
    }
}

//! Camera, microphone and location active indicators from Windows Registry
//! (`HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore`),
//! polled ONLY while the Bell tab or compact indicator consumer requests it (`set_privacy_active`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyIndicators {
    pub camera_active: bool,
    pub mic_active: bool,
    pub location_active: bool,
    pub camera_apps: Vec<String>,
    pub mic_apps: Vec<String>,
    pub location_apps: Vec<String>,
}

static ACTIVE: AtomicBool = AtomicBool::new(false);
static COLLAPSED: AtomicBool = AtomicBool::new(false);
static LAST: LazyLock<Mutex<PrivacyIndicators>> =
    LazyLock::new(|| Mutex::new(PrivacyIndicators::default()));

#[tauri::command]
pub fn set_privacy_active(active: bool) {
    ACTIVE.store(active, Ordering::Relaxed);
}

pub fn set_collapsed(collapsed: bool) {
    COLLAPSED.store(collapsed, Ordering::Relaxed);
}

#[tauri::command]
pub fn privacy_indicators() -> PrivacyIndicators {
    #[cfg(target_os = "windows")]
    {
        let fresh = win_impl::read_indicators();
        *LAST.lock().unwrap() = fresh.clone();
        fresh
    }
    #[cfg(not(target_os = "windows"))]
    {
        LAST.lock().unwrap().clone()
    }
}

pub fn start_poller(app: AppHandle) {
    #[cfg(target_os = "windows")]
    {
        tauri::async_runtime::spawn(async move {
            let mut collapsed_ticks: u8 = 0;
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                if !ACTIVE.load(Ordering::Relaxed) {
                    collapsed_ticks = 0;
                    continue;
                }
                if COLLAPSED.load(Ordering::Relaxed) {
                    collapsed_ticks = collapsed_ticks.wrapping_add(1);
                    // When collapsed on desktop, poll once every ~10 s instead of 2 s.
                    if collapsed_ticks % 5 != 1 {
                        continue;
                    }
                } else {
                    collapsed_ticks = 0;
                }
                let fresh = tokio::task::spawn_blocking(win_impl::read_indicators)
                    .await
                    .unwrap_or_default();
                let changed = {
                    let mut guard = LAST.lock().unwrap();
                    if *guard != fresh {
                        *guard = fresh.clone();
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    let _ = app.emit("privacy-updated", &fresh);
                }
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    let _ = app;
}

#[cfg(target_os = "windows")]
mod win_impl {
    use super::PrivacyIndicators;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_READ, REG_QWORD,
    };

    const BASE: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore";

    pub fn read_indicators() -> PrivacyIndicators {
        let camera_apps = scan_capability("webcam");
        let mic_apps = scan_capability("microphone");
        let location_apps = scan_capability("location");
        PrivacyIndicators {
            camera_active: !camera_apps.is_empty(),
            mic_active: !mic_apps.is_empty(),
            location_active: !location_apps.is_empty(),
            camera_apps,
            mic_apps,
            location_apps,
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn scan_capability(cap: &str) -> Vec<String> {
        let mut out = Vec::new();
        let root_path = format!("{BASE}\\{cap}");
        scan_key(&root_path, false, &mut out);
        scan_key(&format!("{root_path}\\NonPackaged"), true, &mut out);
        out.sort();
        out.dedup();
        out
    }

    fn scan_key(path: &str, is_non_packaged: bool, out: &mut Vec<String>) {
        let wide = to_wide(path);
        let mut hkey = HKEY::default();
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(wide.as_ptr()), Some(0), KEY_READ, &mut hkey) }
            .is_err()
        {
            return;
        }
        let mut index = 0u32;
        let mut name_buf = [0u16; 260];
        loop {
            let mut len = name_buf.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    hkey,
                    index,
                    Some(windows::core::PWSTR(name_buf.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            index += 1;
            if status.is_err() {
                break;
            }
            let sub = String::from_utf16_lossy(&name_buf[..len as usize]);
            if sub == "NonPackaged" {
                continue;
            }
            if is_subkey_active(hkey, &sub) {
                out.push(clean_app_name(&sub, is_non_packaged));
            }
        }
        unsafe {
            let _ = RegCloseKey(hkey);
        }
    }

    fn is_subkey_active(parent: HKEY, sub: &str) -> bool {
        let wide = to_wide(sub);
        let mut hsub = HKEY::default();
        if unsafe { RegOpenKeyExW(parent, PCWSTR(wide.as_ptr()), Some(0), KEY_READ, &mut hsub) }
            .is_err()
        {
            return false;
        }
        let start = read_qword(hsub, "LastUsedTimeStart").unwrap_or(0);
        let stop = read_qword(hsub, "LastUsedTimeStop");
        unsafe {
            let _ = RegCloseKey(hsub);
        }
        start > 0 && stop.map(|v| v == 0).unwrap_or(true)
    }

    fn read_qword(hkey: HKEY, name: &str) -> Option<u64> {
        let wide = to_wide(name);
        let mut ty = 0u32;
        let mut val = 0u64;
        let mut size = std::mem::size_of::<u64>() as u32;
        let ok = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(wide.as_ptr()),
                None,
                Some(&mut ty as *mut u32 as _),
                Some(&mut val as *mut u64 as _),
                Some(&mut size),
            )
        };
        if ok.is_ok() && ty == REG_QWORD.0 {
            Some(val)
        } else {
            None
        }
    }

    fn clean_app_name(raw: &str, non_packaged: bool) -> String {
        if non_packaged {
            // NonPackaged uses `#` in place of `\`: e.g. C:#Program Files#...#ffmpeg.exe
            return raw
                .rsplit('#')
                .next()
                .unwrap_or(raw)
                .trim_end_matches(".exe")
                .to_string();
        }
        raw.split('_').next().unwrap_or(raw).to_string()
    }
}

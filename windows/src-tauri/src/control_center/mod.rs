//! iOS / One UI 9-inspired Control Center backend (Windows native WinRT/Win32).
//!
//! Zero new crates — uses `windows 0.61` features:
//! `Devices_Radios`, `Networking_Connectivity`, `Networking_NetworkOperators`, `Win32_System_Shutdown`.
//!
//! Note: Windows 10/11 has no public non-admin API for the master Airplane Mode switch,
//! so Flight Mode switches all controllable radios (`Wi-Fi` + `Bluetooth`) together while
//! saving their prior states to restore cleanly when disabled, alongside an
//! `ms-settings:network-airplanemode` link.

use std::sync::{LazyLock, Mutex};

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlCenterSnapshot {
    pub wifi_available: bool,
    pub wifi_on: bool,
    pub wifi_ssid: Option<String>,
    pub bluetooth_available: bool,
    pub bluetooth_on: bool,
    pub flight_mode: bool,
    pub hotspot_available: bool,
    pub hotspot_on: bool,
    pub hotspot_clients: u32,
    pub hotspot_error: Option<String>,
    pub display_mode: String,
    pub monitor_count: u32,
    pub volume: Option<i32>,
    pub brightness: Option<u32>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct FlightBackup {
    active: bool,
    prev_wifi: bool,
    prev_bt: bool,
}

static FLIGHT_STATE: LazyLock<Mutex<FlightBackup>> =
    LazyLock::new(|| Mutex::new(FlightBackup::default()));

/// Strict allowlist of Windows Settings URIs opened by Control Center shortcuts.
pub fn allowed_settings_uri(uri: &str) -> bool {
    matches!(
        uri.trim(),
        "ms-settings:"
            | "ms-settings:network-wifi"
            | "ms-settings:bluetooth"
            | "ms-settings:network-airplanemode"
            | "ms-settings:network-mobilehotspot"
            | "ms-settings:display"
            | "ms-settings:nightlight"
    )
}

/// Maps logical projection mode names to `DisplaySwitch.exe` flags.
pub fn projection_arg(mode: &str) -> Option<&'static str> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "internal" => Some("/internal"),
        "clone" => Some("/clone"),
        "extend" => Some("/extend"),
        "external" => Some("/external"),
        _ => None,
    }
}

/// Parses active SSID line from `netsh wlan show interfaces` output.
pub fn parse_wifi_ssid(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        // Skip "BSSID" lines; match exact "SSID : ..." header.
        if let Some(rest) = trimmed.strip_prefix("SSID") {
            let rest = rest.trim_start();
            if let Some(val) = rest.strip_prefix(':') {
                let ssid = val.trim();
                if !ssid.is_empty() {
                    return Some(ssid.to_string());
                }
            }
        }
    }
    None
}

/// Lightweight read-only SSID lookup reused by Startup PC Scan.
pub fn current_wifi_ssid() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        win_impl::wifi_ssid()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

fn plan_flight_toggle(backup: &mut FlightBackup, turn_on: bool, wifi_now: bool, bt_now: bool) -> (bool, bool) {
    if turn_on {
        if !backup.active {
            backup.prev_wifi = wifi_now;
            backup.prev_bt = bt_now;
            backup.active = true;
        }
        (false, false)
    } else {
        let target = if backup.active {
            (backup.prev_wifi, backup.prev_bt)
        } else {
            (true, true)
        };
        backup.active = false;
        target
    }
}

#[cfg(target_os = "windows")]
mod win_impl {
    use std::process::Command;

    use windows::Devices::Radios::{Radio, RadioKind, RadioState};
    use windows::Networking::Connectivity::NetworkInformation;
    use windows::Networking::NetworkOperators::{
        NetworkOperatorTetheringManager, TetheringOperationalState,
    };
    use windows::Win32::System::Shutdown::LockWorkStation;
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CMONITORS};

    use crate::platform::no_console;

    pub fn query_radios() -> (bool, bool, bool, bool) {
        let (mut wifi_avail, mut wifi_on, mut bt_avail, mut bt_on) = (false, false, false, false);
        let Ok(op) = Radio::GetRadiosAsync() else {
            return (false, false, false, false);
        };
        let Ok(radios) = op.get() else {
            return (false, false, false, false);
        };
        for radio in radios {
            let Ok(kind) = radio.Kind() else { continue };
            let is_on = radio.State().ok() == Some(RadioState::On);
            if kind == RadioKind::WiFi {
                wifi_avail = true;
                wifi_on = wifi_on || is_on;
            } else if kind == RadioKind::Bluetooth {
                bt_avail = true;
                bt_on = bt_on || is_on;
            }
        }
        (wifi_avail, wifi_on, bt_avail, bt_on)
    }

    pub fn set_radio(kind: RadioKind, on: bool) -> Result<(), String> {
        let radios = Radio::GetRadiosAsync()
            .map_err(|e| format!("Radios API unavailable: {e}"))?
            .get()
            .map_err(|e| format!("Could not enumerate radios: {e}"))?;
        let target = if on { RadioState::On } else { RadioState::Off };
        let mut found = false;
        for radio in radios {
            if radio.Kind().ok() == Some(kind) {
                found = true;
                let _ = radio
                    .SetStateAsync(target)
                    .map_err(|e| format!("Radio switch failed: {e}"))?
                    .get();
            }
        }
        if found {
            Ok(())
        } else {
            Err("No matching hardware radio found.".into())
        }
    }

    pub fn wifi_ssid() -> Option<String> {
        let mut cmd = Command::new("netsh");
        no_console(&mut cmd);
        let out = cmd.args(["wlan", "show", "interfaces"]).output().ok()?;
        super::parse_wifi_ssid(&String::from_utf8_lossy(&out.stdout))
    }

    pub fn query_hotspot() -> (bool, bool, u32, Option<String>) {
        let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() else {
            return (false, false, 0, Some("No active internet connection".into()));
        };
        let Ok(mgr) = NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile) else {
            return (false, false, 0, Some("Hotspot unavailable on this adapter".into()));
        };
        let state = mgr.TetheringOperationalState().ok();
        let on = state == Some(TetheringOperationalState::On);
        let clients = mgr.ClientCount().unwrap_or(0);
        (true, on, clients, None)
    }

    pub fn set_hotspot(on: bool) -> Result<(), String> {
        let profile = NetworkInformation::GetInternetConnectionProfile()
            .map_err(|_| "No active internet connection for Hotspot.".to_string())?;
        let mgr = NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile)
            .map_err(|e| format!("Hotspot unavailable: {e}"))?;
        if on {
            let _ = mgr
                .StartTetheringAsync()
                .map_err(|e| format!("Could not start Hotspot: {e}"))?
                .get()
                .map_err(|e| format!("Hotspot failed to start: {e}"))?;
        } else {
            let _ = mgr
                .StopTetheringAsync()
                .map_err(|e| format!("Could not stop Hotspot: {e}"))?
                .get()
                .map_err(|e| format!("Hotspot failed to stop: {e}"))?;
        }
        Ok(())
    }

    pub fn monitor_count() -> u32 {
        (unsafe { GetSystemMetrics(SM_CMONITORS) }).max(1) as u32
    }

    pub fn set_projection(flag: &str) -> Result<(), String> {
        let mut cmd = Command::new("DisplaySwitch.exe");
        no_console(&mut cmd);
        cmd.arg(flag)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("DisplaySwitch failed: {e}"))
    }

    pub fn open_uri(uri: &str) -> Result<(), String> {
        let mut cmd = Command::new("cmd");
        no_console(&mut cmd);
        cmd.args(["/C", "start", "", uri])
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not open settings: {e}"))
    }

    pub fn lock_pc() -> Result<(), String> {
        unsafe { LockWorkStation() }.map_err(|e| format!("Could not lock workstation: {e}"))
    }
}

fn build_snapshot() -> ControlCenterSnapshot {
    #[cfg(target_os = "windows")]
    {
        let (wifi_avail, wifi_on, bt_avail, bt_on) = win_impl::query_radios();
        let ssid = if wifi_avail && wifi_on {
            win_impl::wifi_ssid()
        } else {
            None
        };
        let (hs_avail, hs_on, hs_clients, hs_err) = win_impl::query_hotspot();
        let flight = FLIGHT_STATE.lock().unwrap().active
            || ((wifi_avail || bt_avail) && !wifi_on && !bt_on && FLIGHT_STATE.lock().unwrap().active);
        let mon_count = win_impl::monitor_count();
        let display_mode = if mon_count > 1 { "extend" } else { "internal" }.to_string();
        let volume = crate::media::volume::get_system_volume();
        let brightness = crate::environment::brightness::read_sync();
        ControlCenterSnapshot {
            wifi_available: wifi_avail,
            wifi_on,
            wifi_ssid: ssid,
            bluetooth_available: bt_avail,
            bluetooth_on: bt_on,
            flight_mode: flight,
            hotspot_available: hs_avail,
            hotspot_on: hs_on,
            hotspot_clients: hs_clients,
            hotspot_error: hs_err,
            display_mode,
            monitor_count: mon_count,
            volume,
            brightness,
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        ControlCenterSnapshot {
            wifi_available: false,
            wifi_on: false,
            wifi_ssid: None,
            bluetooth_available: false,
            bluetooth_on: false,
            flight_mode: false,
            hotspot_available: false,
            hotspot_on: false,
            hotspot_clients: 0,
            hotspot_error: Some("Windows only".into()),
            display_mode: "internal".into(),
            monitor_count: 1,
            volume: crate::media::volume::get_system_volume(),
            brightness: None,
        }
    }
}

#[tauri::command]
pub async fn cc_snapshot() -> ControlCenterSnapshot {
    tauri::async_runtime::spawn_blocking(build_snapshot)
        .await
        .unwrap_or_else(|_| ControlCenterSnapshot {
            wifi_available: false,
            wifi_on: false,
            wifi_ssid: None,
            bluetooth_available: false,
            bluetooth_on: false,
            flight_mode: false,
            hotspot_available: false,
            hotspot_on: false,
            hotspot_clients: 0,
            hotspot_error: Some("Snapshot error".into()),
            display_mode: "unknown".into(),
            monitor_count: 1,
            volume: None,
            brightness: None,
        })
}

#[tauri::command]
pub async fn cc_set_wifi(on: bool) -> Result<ControlCenterSnapshot, String> {
    #[cfg(target_os = "windows")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            win_impl::set_radio(windows::Devices::Radios::RadioKind::WiFi, on)?;
            if on {
                FLIGHT_STATE.lock().unwrap().active = false;
            }
            Ok::<(), String>(())
        })
        .await
        .map_err(|e| e.to_string())??;
    }
    #[cfg(not(target_os = "windows"))]
    let _ = on;
    Ok(cc_snapshot().await)
}

#[tauri::command]
pub async fn cc_set_bluetooth(on: bool) -> Result<ControlCenterSnapshot, String> {
    #[cfg(target_os = "windows")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            win_impl::set_radio(windows::Devices::Radios::RadioKind::Bluetooth, on)?;
            if on {
                FLIGHT_STATE.lock().unwrap().active = false;
            }
            Ok::<(), String>(())
        })
        .await
        .map_err(|e| e.to_string())??;
    }
    #[cfg(not(target_os = "windows"))]
    let _ = on;
    Ok(cc_snapshot().await)
}

#[tauri::command]
pub async fn cc_set_flight_mode(on: bool) -> Result<ControlCenterSnapshot, String> {
    #[cfg(target_os = "windows")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            let (wifi_avail, wifi_now, bt_avail, bt_now) = win_impl::query_radios();
            let (target_wifi, target_bt) = {
                let mut guard = FLIGHT_STATE.lock().unwrap();
                plan_flight_toggle(&mut guard, on, wifi_now, bt_now)
            };
            if wifi_avail {
                let _ = win_impl::set_radio(windows::Devices::Radios::RadioKind::WiFi, target_wifi);
            }
            if bt_avail {
                let _ = win_impl::set_radio(windows::Devices::Radios::RadioKind::Bluetooth, target_bt);
            }
            Ok::<(), String>(())
        })
        .await
        .map_err(|e| e.to_string())??;
    }
    #[cfg(not(target_os = "windows"))]
    let _ = on;
    Ok(cc_snapshot().await)
}

#[tauri::command]
pub async fn cc_set_hotspot(on: bool) -> Result<ControlCenterSnapshot, String> {
    #[cfg(target_os = "windows")]
    {
        tauri::async_runtime::spawn_blocking(move || win_impl::set_hotspot(on))
            .await
            .map_err(|e| e.to_string())??;
    }
    #[cfg(not(target_os = "windows"))]
    let _ = on;
    Ok(cc_snapshot().await)
}

#[tauri::command]
pub async fn cc_set_projection(mode: String) -> Result<ControlCenterSnapshot, String> {
    let flag = projection_arg(&mode).ok_or_else(|| format!("Invalid projection mode: {mode}"))?;
    #[cfg(target_os = "windows")]
    {
        tauri::async_runtime::spawn_blocking(move || win_impl::set_projection(flag))
            .await
            .map_err(|e| e.to_string())??;
    }
    #[cfg(not(target_os = "windows"))]
    let _ = flag;
    let mut snap = cc_snapshot().await;
    snap.display_mode = mode;
    Ok(snap)
}

#[tauri::command]
pub fn cc_open_settings(uri: String) -> Result<(), String> {
    if !allowed_settings_uri(&uri) {
        return Err("Unsupported settings URI.".into());
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::open_uri(&uri)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(())
    }
}

#[tauri::command]
pub fn cc_lock_pc() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        win_impl::lock_pc()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("Lock PC is only supported on Windows.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_uri_allowlist_and_projection_flags() {
        assert!(allowed_settings_uri("ms-settings:network-wifi"));
        assert!(allowed_settings_uri("ms-settings:bluetooth"));
        assert!(allowed_settings_uri("ms-settings:network-airplanemode"));
        assert!(allowed_settings_uri("ms-settings:network-mobilehotspot"));
        assert!(allowed_settings_uri("ms-settings:nightlight"));
        assert!(!allowed_settings_uri("https://example.com"));
        assert!(!allowed_settings_uri("cmd.exe"));

        assert_eq!(projection_arg("internal"), Some("/internal"));
        assert_eq!(projection_arg("clone"), Some("/clone"));
        assert_eq!(projection_arg("extend"), Some("/extend"));
        assert_eq!(projection_arg("external"), Some("/external"));
        assert_eq!(projection_arg("bogus"), None);
    }

    #[test]
    fn parses_wifi_ssid_without_bssid_collision() {
        let sample = "
    State                  : connected
    SSID                   : HomeFiber-5G
    BSSID                  : aa:bb:cc:dd:ee:ff
        ";
        assert_eq!(parse_wifi_ssid(sample).as_deref(), Some("HomeFiber-5G"));
        assert_eq!(parse_wifi_ssid("State : disconnected\nBSSID : 11:22\n"), None);
    }

    #[test]
    fn flight_mode_saves_and_restores_prior_radios() {
        let mut b = FlightBackup::default();
        assert_eq!(plan_flight_toggle(&mut b, true, true, false), (false, false));
        assert!(b.active);
        assert_eq!(plan_flight_toggle(&mut b, false, false, false), (true, false));
        assert!(!b.active);
    }
}

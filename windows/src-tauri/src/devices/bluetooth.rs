//! Windows Bluetooth & audio/earbud battery monitor.
//! Enumerates paired/connected Bluetooth Classic & BLE devices via WinRT
//! `DeviceInformation` (AEP + PnP battery property + BLE GATT 0x180F fallback)
//! and emits `bluetooth-connected` when a device transitions to connected so
//! the notch can show an instant earbud battery banner.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BluetoothDeviceInfo {
    pub id: String,
    pub name: String,
    pub connected: bool,
    pub battery_percent: Option<u8>,
    pub is_audio: bool,
    pub kind: String,
}

static KNOWN: LazyLock<Mutex<Vec<BluetoothDeviceInfo>>> = LazyLock::new(|| Mutex::new(Vec::new()));
static BANNER_ENABLED: AtomicBool = AtomicBool::new(true);
static LAST_SCAN: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(|| Mutex::new(None));

pub fn sync_settings(settings: &crate::settings::Settings) {
    BANNER_ENABLED.store(settings.bell.bluetooth_banner_enabled, Ordering::Relaxed);
}

/// Returns the last scanned Bluetooth device list without triggering a new scan.
pub fn cached_devices() -> Vec<BluetoothDeviceInfo> {
    KNOWN.lock().unwrap().clone()
}

#[tauri::command]
pub async fn bluetooth_devices() -> Vec<BluetoothDeviceInfo> {
    #[cfg(target_os = "windows")]
    {
        let stale = match *LAST_SCAN.lock().unwrap() {
            Some(t) if t.elapsed() < Duration::from_secs(10) => false,
            _ => true,
        };
        if stale {
            let list = tokio::task::spawn_blocking(win_impl::scan_devices)
                .await
                .unwrap_or_default();
            *LAST_SCAN.lock().unwrap() = Some(Instant::now());
            *KNOWN.lock().unwrap() = list.clone();
            return list;
        }
    }
    KNOWN.lock().unwrap().clone()
}

pub fn start_watcher(app: AppHandle) {
    #[cfg(target_os = "windows")]
    {
        tauri::async_runtime::spawn(async move {
            let mut prev_connected: HashMap<String, bool> = HashMap::new();
            let mut first_pass = true;
            loop {
                if !BANNER_ENABLED.load(Ordering::Relaxed) {
                    first_pass = true;
                    tokio::time::sleep(Duration::from_secs(15)).await;
                    continue;
                }

                let list = tokio::task::spawn_blocking(win_impl::scan_devices)
                    .await
                    .unwrap_or_default();
                *LAST_SCAN.lock().unwrap() = Some(Instant::now());

                if !first_pass {
                    for dev in &list {
                        let was = prev_connected.get(&dev.id).copied().unwrap_or(false);
                        if dev.connected && !was {
                            let _ = app.emit("bluetooth-connected", dev);
                        }
                    }
                }
                first_pass = false;
                prev_connected.clear();
                for dev in &list {
                    prev_connected.insert(dev.id.clone(), dev.connected);
                }

                let changed = {
                    let mut guard = KNOWN.lock().unwrap();
                    if *guard != list {
                        *guard = list.clone();
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    let _ = app.emit("bluetooth-updated", &list);
                }
                tokio::time::sleep(Duration::from_secs(15)).await;
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    let _ = app;
}

#[cfg(target_os = "windows")]
mod win_impl {
    use super::BluetoothDeviceInfo;
    use std::collections::HashMap;
    use windows::core::{HSTRING, IInspectable, Interface};
    use windows::Devices::Bluetooth::BluetoothLEDevice;
    use windows::Devices::Bluetooth::GenericAttributeProfile::{
        GattCharacteristicUuids, GattCommunicationStatus, GattDeviceService, GattServiceUuids,
    };
    use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind};
    use windows::Storage::Streams::DataReader;

    const PROP_CONNECTED: &str = "System.Devices.Aep.IsConnected";
    const PROP_CONTAINER: &str = "System.Devices.Aep.ContainerId";
    const PROP_CATEGORY: &str = "System.Devices.Aep.Category";
    // DEVPKEY_Device_BatteryPercentage `{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2`
    const PROP_BATTERY_PNP: &str = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";
    const PROP_CONTAINER_PNP: &str = "System.Devices.ContainerId";

    pub fn scan_devices() -> Vec<BluetoothDeviceInfo> {
        let mut battery_by_container: HashMap<String, u8> = HashMap::new();
        scan_pnp_batteries(&mut battery_by_container);

        let aqs = HSTRING::from(
            "System.Devices.Aep.ProtocolId:=\"{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}\" OR System.Devices.Aep.ProtocolId:=\"{bb7bb05e-5972-42b5-94fc-76eaa7084d49}\"",
        );

        let Ok(op) = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
            &aqs,
            None,
            DeviceInformationKind::AssociationEndpoint,
        ) else {
            return Vec::new();
        };
        let Ok(col) = op.get() else {
            return Vec::new();
        };

        let mut out = Vec::new();
        for info in &col {
            let Ok(id) = info.Id().map(|s| s.to_string()) else {
                continue;
            };
            let name = info.Name().map(|s| s.to_string()).unwrap_or_default();
            if name.trim().is_empty() {
                continue;
            }
            let props_map = info.Properties().ok();
            let connected = props_map
                .as_ref()
                .and_then(|m| m.Lookup(&HSTRING::from(PROP_CONNECTED)).ok())
                .and_then(|v| prop_bool(&v))
                .unwrap_or(false);
            let container = props_map
                .as_ref()
                .and_then(|m| m.Lookup(&HSTRING::from(PROP_CONTAINER)).ok())
                .map(|v| prop_string(&v))
                .unwrap_or_default();
            let category = props_map
                .as_ref()
                .and_then(|m| m.Lookup(&HSTRING::from(PROP_CATEGORY)).ok())
                .map(|v| prop_string(&v).to_lowercase())
                .unwrap_or_default();

            let is_audio = category.contains("audio")
                || category.contains("headphone")
                || category.contains("headset")
                || category.contains("speaker")
                || name.to_lowercase().contains("buds")
                || name.to_lowercase().contains("airpods")
                || name.to_lowercase().contains("head");

            let mut battery = battery_by_container.get(&container).copied();
            if battery.is_none() && connected && id.contains("BluetoothLE") {
                battery = read_ble_battery(&id);
            }

            let kind = if id.contains("BluetoothLE") {
                "ble".to_string()
            } else {
                "classic".to_string()
            };

            out.push(BluetoothDeviceInfo {
                id,
                name,
                connected,
                battery_percent: battery.map(|b| b.min(100)),
                is_audio,
                kind,
            });
        }

        out.sort_by(|a, b| {
            b.connected
                .cmp(&a.connected)
                .then_with(|| b.is_audio.cmp(&a.is_audio))
                .then_with(|| a.name.cmp(&b.name))
        });
        out
    }

    fn scan_pnp_batteries(map: &mut HashMap<String, u8>) {
        let aqs = HSTRING::from("System.Devices.EnumeratorName:=\"BTHENUM\" OR System.Devices.EnumeratorName:=\"BTHLE\"");
        let Ok(op) = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
            &aqs,
            None,
            DeviceInformationKind::Device,
        ) else {
            return;
        };
        let Ok(col) = op.get() else {
            return;
        };
        for info in &col {
            let Ok(m) = info.Properties() else { continue };
            let bat = m
                .Lookup(&HSTRING::from(PROP_BATTERY_PNP))
                .ok()
                .and_then(|v| prop_u8(&v));
            let cont = m
                .Lookup(&HSTRING::from(PROP_CONTAINER_PNP))
                .ok()
                .map(|v| prop_string(&v))
                .unwrap_or_default();
            if let (Some(pct), false) = (bat, cont.is_empty()) {
                map.entry(cont).or_insert(pct);
            }
        }
    }

    fn read_ble_battery(id: &str) -> Option<u8> {
        let dev = BluetoothLEDevice::FromIdAsync(&HSTRING::from(id)).ok()?.get().ok()?;
        let svc_uuid = GattServiceUuids::Battery().ok()?;
        let res = dev.GetGattServicesForUuidAsync(svc_uuid).ok()?.get().ok()?;
        if res.Status().ok()? != GattCommunicationStatus::Success {
            return None;
        }
        let services = res.Services().ok()?;
        let svc: GattDeviceService = services.GetAt(0).ok()?;
        let ch_uuid = GattCharacteristicUuids::BatteryLevel().ok()?;
        let chars_res = svc.GetCharacteristicsForUuidAsync(ch_uuid).ok()?.get().ok()?;
        if chars_res.Status().ok()? != GattCommunicationStatus::Success {
            return None;
        }
        let ch = chars_res.Characteristics().ok()?.GetAt(0).ok()?;
        let val_res = ch.ReadValueAsync().ok()?.get().ok()?;
        if val_res.Status().ok()? != GattCommunicationStatus::Success {
            return None;
        }
        let buf = val_res.Value().ok()?;
        let reader = DataReader::FromBuffer(&buf).ok()?;
        reader.ReadByte().ok()
    }

    fn prop_bool(v: &IInspectable) -> Option<bool> {
        v.cast::<windows::Foundation::IPropertyValue>()
            .ok()
            .and_then(|pv| pv.GetBoolean().ok())
    }

    fn prop_u8(v: &IInspectable) -> Option<u8> {
        let pv = v.cast::<windows::Foundation::IPropertyValue>().ok()?;
        pv.GetUInt8()
            .ok()
            .or_else(|| pv.GetInt32().ok().map(|x| x.clamp(0, 100) as u8))
            .or_else(|| pv.GetUInt32().ok().map(|x| x.min(100) as u8))
    }

    fn prop_string(v: &IInspectable) -> String {
        if let Ok(pv) = v.cast::<windows::Foundation::IPropertyValue>() {
            if let Ok(g) = pv.GetGuid() {
                return format!("{g:?}");
            }
            if let Ok(s) = pv.GetString() {
                return s.to_string();
            }
        }
        String::new()
    }
}

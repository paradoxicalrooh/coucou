// System telemetry (CPU, memory, network speed, disks, battery, uptime, user idle).
//
// Polls every 1.5 s ONLY while the Home tab is visible (set_system_stats_active(true))
// or while Mochi vitals are active on screen — costing 0% CPU when hidden.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

const POLL_INTERVAL: Duration = Duration::from_millis(1500);

static ACTIVE: AtomicBool = AtomicBool::new(false);
static POLLER_STARTED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub mount: String,
    pub name: String,
    pub free_gb: f64,
    pub total_gb: f64,
    pub used_percent: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BatteryInfo {
    pub present: bool,
    pub percent: u8,
    pub is_charging: bool,
    pub remaining_minutes: Option<u32>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SystemStats {
    pub cpu_percent: f64,
    pub memory_used_gb: f64,
    pub memory_total_gb: f64,
    pub memory_percent: f64,
    pub net_down_bps: f64,
    pub net_up_bps: f64,
    pub disks: Vec<DiskInfo>,
    pub battery: Option<BatteryInfo>,
    pub uptime_seconds: u64,
    pub user_idle_seconds: u64,
}

#[derive(Default)]
struct Sampler {
    prev_cpu: Option<(u64, u64)>, // (busy, total)
    prev_net: Option<(u64, u64, Instant)>, // (rx_bytes, tx_bytes, timestamp)
}

impl Sampler {
    fn sample(&mut self) -> SystemStats {
        let now = Instant::now();
        let cpu_percent = match read_cpu_ticks() {
            Some((busy, total)) => {
                let pct = match self.prev_cpu {
                    Some((pb, pt)) if total > pt => {
                        ((busy.saturating_sub(pb)) as f64 / (total - pt) as f64 * 100.0).clamp(0.0, 100.0)
                    }
                    _ => 0.0,
                };
                self.prev_cpu = Some((busy, total));
                pct
            }
            None => 0.0,
        };

        let (memory_used_gb, memory_total_gb, memory_percent) = read_memory().unwrap_or((0.0, 0.0, 0.0));

        let (net_down_bps, net_up_bps) = match read_net_bytes() {
            Some((rx, tx)) => {
                let rates = match self.prev_net {
                    Some((prx, ptx, prev_t)) => {
                        let dt = now.duration_since(prev_t).as_secs_f64();
                        if dt > 0.05 && rx >= prx && tx >= ptx {
                            ((rx - prx) as f64 / dt, (tx - ptx) as f64 / dt)
                        } else {
                            (0.0, 0.0)
                        }
                    }
                    None => (0.0, 0.0),
                };
                self.prev_net = Some((rx, tx, now));
                rates
            }
            None => (0.0, 0.0),
        };

        SystemStats {
            cpu_percent,
            memory_used_gb,
            memory_total_gb,
            memory_percent,
            net_down_bps,
            net_up_bps,
            disks: read_disks(),
            battery: read_battery(),
            uptime_seconds: read_uptime_seconds(),
            user_idle_seconds: read_user_idle_seconds(),
        }
    }
}

#[tauri::command]
pub fn set_system_stats_active(active: bool) {
    ACTIVE.store(active, Ordering::Relaxed);
}

pub fn user_idle_seconds() -> u64 {
    read_user_idle_seconds()
}

#[tauri::command]
pub fn get_system_stats() -> SystemStats {
    let mut s = Sampler::default();
    s.sample()
}

pub fn start_poller(app: AppHandle) {
    if POLLER_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let mut sampler = Sampler::default();
        loop {
            if ACTIVE.load(Ordering::Relaxed) {
                let stats = sampler.sample();
                let _ = app.emit("system-stats", stats);
            } else {
                // Reset delta baselines while paused so the first frame back doesn't spike.
                sampler.prev_net = None;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    });
}

// ── Windows implementation ────────────────────────────────────────────────────

#[cfg(target_os = "windows")]
fn read_cpu_ticks() -> Option<(u64, u64)> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetSystemTimes;

    fn ft_u64(ft: FILETIME) -> u64 {
        ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
    }

    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    let idle = ft_u64(idle);
    let total = ft_u64(kernel).saturating_add(ft_u64(user));
    let busy = total.saturating_sub(idle);
    Some((busy, total))
}

#[cfg(target_os = "windows")]
fn read_memory() -> Option<(f64, f64, f64)> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut ms = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut ms) }.ok()?;
    let total = ms.ullTotalPhys as f64;
    let avail = ms.ullAvailPhys as f64;
    let used = (total - avail).max(0.0);
    let gb = 1024.0 * 1024.0 * 1024.0;
    let pct = if total > 0.0 { (used / total * 100.0).clamp(0.0, 100.0) } else { 0.0 };
    Some((used / gb, total / gb, pct))
}

#[cfg(target_os = "windows")]
fn read_net_bytes() -> Option<(u64, u64)> {
    use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    let err = unsafe { GetIfTable2(&mut table) };
    if err.is_err() || table.is_null() {
        return None;
    }
    let (mut rx, mut tx) = (0u64, 0u64);
    unsafe {
        let num = (*table).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), num);
        for row in rows {
            // Skip loopback (type 24), down interfaces, or filter interfaces (bit 2 of _bitfield).
            if row.Type == 24 || row.OperStatus != IfOperStatusUp {
                continue;
            }
            if (row.InterfaceAndOperStatusFlags._bitfield & 0x04) != 0 {
                continue;
            }
            rx = rx.saturating_add(row.InOctets);
            tx = tx.saturating_add(row.OutOctets);
        }
        FreeMibTable(table as *const _);
    }
    Some((rx, tx))
}

#[cfg(target_os = "windows")]
fn read_disks() -> Vec<DiskInfo> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDriveStringsW, GetVolumeInformationW,
    };

    const DRIVE_FIXED: u32 = 3;
    let mut buf = [0u16; 512];
    let len = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) } as usize;
    if len == 0 || len > buf.len() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let gb = 1024.0 * 1024.0 * 1024.0;
    for slice in buf[..len].split(|&c| c == 0).filter(|s| !s.is_empty()) {
        let mount = String::from_utf16_lossy(slice);
        let mut wide: Vec<u16> = slice.to_vec();
        wide.push(0);
        if unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) } != DRIVE_FIXED {
            continue;
        }
        let (mut free_avail, mut total_bytes, mut total_free) = (0u64, 0u64, 0u64);
        if unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                Some(&mut free_avail),
                Some(&mut total_bytes),
                Some(&mut total_free),
            )
        }
        .is_err()
            || total_bytes == 0
        {
            continue;
        }
        let mut vol_name = [0u16; 128];
        let name = if unsafe {
            GetVolumeInformationW(PCWSTR(wide.as_ptr()), Some(&mut vol_name), None, None, None, None)
        }
        .is_ok()
        {
            let end = vol_name.iter().position(|&c| c == 0).unwrap_or(vol_name.len());
            String::from_utf16_lossy(&vol_name[..end])
        } else {
            String::new()
        };
        let total_gb = total_bytes as f64 / gb;
        let free_gb = free_avail as f64 / gb;
        let used_percent = ((total_bytes.saturating_sub(free_avail)) as f64 / total_bytes as f64 * 100.0).clamp(0.0, 100.0);
        out.push(DiskInfo {
            mount,
            name,
            free_gb,
            total_gb,
            used_percent,
        });
    }
    out
}

#[cfg(target_os = "windows")]
fn read_battery() -> Option<BatteryInfo> {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
    // 128 = no system battery, 255 = unknown.
    if status.BatteryFlag == 128 || status.BatteryLifePercent == 255 {
        return None;
    }
    let remaining_minutes = if status.BatteryLifeTime != u32::MAX && status.BatteryLifeTime > 0 {
        Some(status.BatteryLifeTime / 60)
    } else {
        None
    };
    Some(BatteryInfo {
        present: true,
        percent: status.BatteryLifePercent.min(100),
        is_charging: status.ACLineStatus == 1 || (status.BatteryFlag & 8) != 0,
        remaining_minutes,
    })
}

#[cfg(target_os = "windows")]
fn read_uptime_seconds() -> u64 {
    unsafe { windows::Win32::System::SystemInformation::GetTickCount64() / 1000 }
}

#[cfg(target_os = "windows")]
fn read_user_idle_seconds() -> u64 {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    let mut lii = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if !unsafe { GetLastInputInfo(&mut lii) }.as_bool() {
        return 0;
    }
    let now = unsafe { GetTickCount() };
    (now.wrapping_sub(lii.dwTime) / 1000) as u64
}

// ── Linux fallback ────────────────────────────────────────────────────────────

#[cfg(not(target_os = "windows"))]
fn read_cpu_ticks() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    let line = text.lines().next()?.strip_prefix("cpu ")?;
    let nums: Vec<u64> = line.split_whitespace().filter_map(|n| n.parse().ok()).collect();
    if nums.len() < 4 {
        return None;
    }
    let idle = nums[3] + nums.get(4).copied().unwrap_or(0);
    let total: u64 = nums.iter().sum();
    Some((total.saturating_sub(idle), total))
}

#[cfg(not(target_os = "windows"))]
fn read_memory() -> Option<(f64, f64, f64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let mut total_kb = 0u64;
    let mut avail_kb = 0u64;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("MemTotal:") {
            total_kb = v.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("MemAvailable:") {
            avail_kb = v.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
        }
    }
    if total_kb == 0 {
        return None;
    }
    let used_kb = total_kb.saturating_sub(avail_kb);
    let gb = 1024.0 * 1024.0;
    Some((used_kb as f64 / gb, total_kb as f64 / gb, (used_kb as f64 / total_kb as f64 * 100.0).clamp(0.0, 100.0)))
}

#[cfg(not(target_os = "windows"))]
fn read_net_bytes() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/net/dev").ok()?;
    let (mut rx, mut tx) = (0u64, 0u64);
    for line in text.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else { continue };
        if iface.trim() == "lo" {
            continue;
        }
        let cols: Vec<u64> = rest.split_whitespace().filter_map(|s| s.parse().ok()).collect();
        if cols.len() >= 9 {
            rx = rx.saturating_add(cols[0]);
            tx = tx.saturating_add(cols[8]);
        }
    }
    Some((rx, tx))
}

#[cfg(not(target_os = "windows"))]
fn read_disks() -> Vec<DiskInfo> {
    Vec::new()
}

#[cfg(not(target_os = "windows"))]
fn read_battery() -> Option<BatteryInfo> {
    None
}

#[cfg(not(target_os = "windows"))]
fn read_uptime_seconds() -> u64 {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .map(|s| s as u64)
        .unwrap_or(0)
}

#[cfg(not(target_os = "windows"))]
fn read_user_idle_seconds() -> u64 {
    0
}

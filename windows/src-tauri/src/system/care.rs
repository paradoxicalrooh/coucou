//! OpenUltron-style **one-shot** Startup PC Scan & guarded PC Care toolkit.
//!
//! Resource discipline:
//! - NO background polling loop (0% idle CPU, 0 MB idle RAM).
//! - Startup scan runs ONCE ~3 s after boot in `spawn_blocking`.
//! - `%TEMP%` scan is strictly capped (max 4,000 entries, depth 4) so huge temp
//!   folders never stall disk or CPU.
//! - Destructive actions (`clean_temp`, `close_process`) require `confirmed: true`
//!   and enforce a critical OS process deny-list.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::stats::{get_system_stats, SystemStats};

const MAX_TEMP_ENTRIES: usize = 4_000;
const MAX_TEMP_DEPTH: usize = 4;
const TEMP_MIN_AGE_SECS: u64 = 24 * 3600;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProcessStat {
    pub pid: u32,
    pub name: String,
    pub memory_mb: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StartupItem {
    pub name: String,
    pub source: String,
    pub command: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupScanReport {
    pub stats: SystemStats,
    pub wifi_ssid: Option<String>,
    pub earbuds_name: Option<String>,
    pub earbuds_battery: Option<u8>,
    pub top_processes: Vec<ProcessStat>,
    pub startup_count: usize,
    pub temp_mb: f64,
    pub alerts: Vec<String>,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TempCleanResult {
    pub ok: bool,
    pub deleted_files: u64,
    pub freed_mb: f64,
    pub message: String,
}

/// Pure alert computation (unit-tested).
pub fn compute_alerts(stats: &SystemStats, temp_mb: f64) -> Vec<String> {
    let mut alerts = Vec::new();
    if stats.memory_percent >= 85.0 {
        alerts.push(format!("High RAM usage: {}%", stats.memory_percent.round() as u32));
    }
    for d in &stats.disks {
        let free_pct = if d.total_gb > 0.0 {
            (d.free_gb / d.total_gb) * 100.0
        } else {
            100.0
        };
        if d.total_gb >= 10.0 && free_pct < 10.0 {
            alerts.push(format!("Low disk space on {}: {:.1} GB free", d.mount, d.free_gb));
        }
    }
    if let Some(b) = &stats.battery {
        if b.present && !b.is_charging && b.percent <= 20 {
            alerts.push(format!("Low battery: {}%", b.percent));
        }
    }
    if temp_mb >= 2048.0 {
        alerts.push(format!("Temp folder is {:.1} GB", temp_mb / 1024.0));
    }
    alerts
}

/// Pure summary line for the proactive Mochi placard.
pub fn format_summary(stats: &SystemStats, alerts: &[String]) -> String {
    let mut parts = vec![format!("RAM {}%", stats.memory_percent.round() as u32)];
    if let Some(d) = stats.disks.first() {
        parts.push(format!("{} {:.0} GB free", d.mount.trim_end_matches('\\'), d.free_gb));
    }
    if let Some(b) = &stats.battery {
        if b.present {
            parts.push(format!("Bat {}%", b.percent));
        }
    }
    if alerts.is_empty() {
        format!("PC Ready · {}", parts.join(" · "))
    } else {
        format!("{} · {} alert{}", parts.join(" · "), alerts.len(), if alerts.len() == 1 { "" } else { "s" })
    }
}

/// Critical system processes that PC Care must never offer to close.
pub fn is_protected_process(name: &str) -> bool {
    let low = name.trim().to_ascii_lowercase();
    let stem = low.strip_suffix(".exe").unwrap_or(&low);
    matches!(
        stem,
        "system"
            | "idle"
            | "registry"
            | "smss"
            | "csrss"
            | "wininit"
            | "winlogon"
            | "services"
            | "lsass"
            | "svchost"
            | "dwm"
            | "explorer"
            | "coucou"
            | "coucou-hook"
            | "taskmgr"
            | "fontdrvhost"
            | "sihost"
            | "audiodg"
    )
}

#[cfg(windows)]
pub fn read_top_processes(limit: usize) -> Vec<ProcessStat> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ};

    let mut list: Vec<ProcessStat> = Vec::new();
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return list;
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            let pid = entry.th32ProcessID;
            if pid > 4 {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                if let Ok(ph) = unsafe {
                    OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid)
                } {
                    let mut pmc = PROCESS_MEMORY_COUNTERS::default();
                    let ok = unsafe {
                        GetProcessMemoryInfo(
                            ph,
                            &mut pmc,
                            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                        )
                    };
                    let _ = unsafe { CloseHandle(ph) };
                    if ok.is_ok() {
                        let mb = (pmc.WorkingSetSize as f64) / (1024.0 * 1024.0);
                        if mb >= 10.0 {
                            list.push(ProcessStat {
                                pid,
                                name,
                                memory_mb: (mb * 10.0).round() / 10.0,
                            });
                        }
                    }
                }
            }
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }
    let _ = unsafe { CloseHandle(snap) };
    list.sort_by(|a, b| b.memory_mb.partial_cmp(&a.memory_mb).unwrap_or(std::cmp::Ordering::Equal));
    list.truncate(limit.clamp(1, 30));
    list
}

#[cfg(not(windows))]
pub fn read_top_processes(_limit: usize) -> Vec<ProcessStat> {
    Vec::new()
}

#[cfg(windows)]
pub fn read_startup_apps() -> Vec<StartupItem> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
        KEY_READ, REG_VALUE_TYPE,
    };

    fn read_key(root: HKEY, sub: &str, source: &str, out: &mut Vec<StartupItem>) {
        let wide: Vec<u16> = sub.encode_utf16().chain(Some(0)).collect();
        let mut hkey = HKEY::default();
        if unsafe { RegOpenKeyExW(root, PCWSTR(wide.as_ptr()), Some(0), KEY_READ, &mut hkey) }.is_err() {
            return;
        }
        let mut idx = 0u32;
        loop {
            let mut name_buf = [0u16; 256];
            let mut name_len = name_buf.len() as u32;
            let mut data_buf = [0u8; 1024];
            let mut data_len = data_buf.len() as u32;
            let mut val_type = REG_VALUE_TYPE::default();
            let err = unsafe {
                RegEnumValueW(
                    hkey,
                    idx,
                    Some(windows::core::PWSTR(name_buf.as_mut_ptr())),
                    &mut name_len,
                    None,
                    Some(&mut val_type.0),
                    Some(data_buf.as_mut_ptr()),
                    Some(&mut data_len),
                )
            };
            if err.is_err() {
                break;
            }
            let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let words_len = (data_len as usize) / 2;
            let cmd = if words_len > 0 {
                let slice: Vec<u16> = data_buf[..words_len * 2]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&w| w != 0)
                    .collect();
                String::from_utf16_lossy(&slice)
            } else {
                String::new()
            };
            if !name.is_empty() {
                out.push(StartupItem {
                    name,
                    source: source.to_string(),
                    command: cmd,
                });
            }
            idx += 1;
            if idx > 128 {
                break;
            }
        }
        let _ = unsafe { RegCloseKey(hkey) };
    }

    let mut out = Vec::new();
    let run_path = r"Software\Microsoft\Windows\CurrentVersion\Run";
    read_key(HKEY_CURRENT_USER, run_path, "Current User", &mut out);
    read_key(HKEY_LOCAL_MACHINE, run_path, "All Users", &mut out);
    out
}

#[cfg(not(windows))]
pub fn read_startup_apps() -> Vec<StartupItem> {
    Vec::new()
}

fn temp_root() -> PathBuf {
    std::env::temp_dir()
}

/// Bounded read-only scan of `%TEMP%` (never stalls on huge directories).
pub fn temp_dir_size_mb() -> f64 {
    let mut stack = vec![(temp_root(), 0usize)];
    let mut seen = 0usize;
    let mut bytes = 0u64;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            seen += 1;
            if seen > MAX_TEMP_ENTRIES {
                return ((bytes as f64 / (1024.0 * 1024.0)) * 10.0).round() / 10.0;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_file() {
                bytes = bytes.saturating_add(meta.len());
            } else if meta.is_dir() && depth < MAX_TEMP_DEPTH {
                stack.push((entry.path(), depth + 1));
            }
        }
    }
    ((bytes as f64 / (1024.0 * 1024.0)) * 10.0).round() / 10.0
}

fn clean_temp_older_than(root: &Path, min_age: Duration) -> (u64, u64) {
    let now = SystemTime::now();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut deleted = 0u64;
    let mut freed = 0u64;
    let mut seen = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            seen += 1;
            if seen > MAX_TEMP_ENTRIES {
                return (deleted, freed);
            }
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() && depth < MAX_TEMP_DEPTH {
                stack.push((path, depth + 1));
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let old = meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .is_some_and(|age| age >= min_age);
            if old {
                let len = meta.len();
                if std::fs::remove_file(&path).is_ok() {
                    deleted += 1;
                    freed = freed.saturating_add(len);
                }
            }
        }
    }
    (deleted, freed)
}

pub fn build_startup_scan() -> StartupScanReport {
    let stats = get_system_stats();
    let top_processes = read_top_processes(3);
    let startup_count = read_startup_apps().len();
    let temp_mb = temp_dir_size_mb();
    let alerts = compute_alerts(&stats, temp_mb);
    let summary = format_summary(&stats, &alerts);
    let wifi_ssid = crate::control_center::current_wifi_ssid();
    let earbuds = crate::devices::bluetooth::cached_devices()
        .into_iter()
        .find(|d| d.connected && d.battery_percent.is_some());
    StartupScanReport {
        stats,
        wifi_ssid,
        earbuds_name: earbuds.as_ref().map(|d| d.name.clone()),
        earbuds_battery: earbuds.and_then(|d| d.battery_percent),
        top_processes,
        startup_count,
        temp_mb,
        alerts,
        summary,
    }
}

// ── Tauri commands ────────────────────────────────────────────────────────────

#[tauri::command]
pub async fn startup_scan_now() -> StartupScanReport {
    tauri::async_runtime::spawn_blocking(build_startup_scan)
        .await
        .unwrap_or_else(|_| {
            let stats = get_system_stats();
            StartupScanReport {
                summary: "PC Ready".into(),
                stats,
                wifi_ssid: None,
                earbuds_name: None,
                earbuds_battery: None,
                top_processes: Vec::new(),
                startup_count: 0,
                temp_mb: 0.0,
                alerts: Vec::new(),
            }
        })
}

#[tauri::command]
pub async fn pc_care_top_processes(limit: Option<usize>) -> Vec<ProcessStat> {
    let n = limit.unwrap_or(10);
    tauri::async_runtime::spawn_blocking(move || read_top_processes(n))
        .await
        .unwrap_or_default()
}

#[tauri::command]
pub async fn pc_care_startup_apps() -> Vec<StartupItem> {
    tauri::async_runtime::spawn_blocking(read_startup_apps)
        .await
        .unwrap_or_default()
}

#[tauri::command]
pub async fn pc_care_temp_size_mb() -> f64 {
    tauri::async_runtime::spawn_blocking(temp_dir_size_mb)
        .await
        .unwrap_or(0.0)
}

#[tauri::command]
pub async fn pc_care_clean_temp(confirmed: bool) -> TempCleanResult {
    if !confirmed {
        return TempCleanResult {
            ok: false,
            deleted_files: 0,
            freed_mb: 0.0,
            message: "Confirmation required before cleaning temporary files.".into(),
        };
    }
    tauri::async_runtime::spawn_blocking(|| {
        let (deleted, freed) = clean_temp_older_than(&temp_root(), Duration::from_secs(TEMP_MIN_AGE_SECS));
        let freed_mb = ((freed as f64 / (1024.0 * 1024.0)) * 10.0).round() / 10.0;
        TempCleanResult {
            ok: true,
            deleted_files: deleted,
            freed_mb,
            message: format!("Cleaned {deleted} old temp files ({freed_mb:.1} MB freed)."),
        }
    })
    .await
    .unwrap_or_else(|e| TempCleanResult {
        ok: false,
        deleted_files: 0,
        freed_mb: 0.0,
        message: e.to_string(),
    })
}

#[tauri::command]
pub async fn pc_care_close_process(pid: u32, name: String, confirmed: bool) -> Result<String, String> {
    if !confirmed {
        return Err("Confirmation required before closing an app.".into());
    }
    if pid <= 4 || is_protected_process(&name) {
        return Err(format!("Refused to close protected system process: {name}"));
    }
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn_blocking(move || {
            use windows::core::BOOL;
            use windows::Win32::Foundation::{HWND, LPARAM};
            use windows::Win32::UI::WindowsAndMessaging::{
                EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
            };
            struct Ctx {
                pid: u32,
                posted: usize,
            }
            unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
                let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
                let mut wpid = 0u32;
                unsafe { GetWindowThreadProcessId(hwnd, Some(&mut wpid)) };
                if wpid == ctx.pid {
                    let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, Default::default(), Default::default()) };
                    ctx.posted += 1;
                }
                BOOL(1)
            }
            let mut ctx = Ctx { pid, posted: 0 };
            let _ = unsafe { EnumWindows(Some(cb), LPARAM((&mut ctx as *mut Ctx) as isize)) };
            if ctx.posted > 0 {
                Ok(format!("Sent close request to {name} ({pid})."))
            } else {
                Err(format!("No closable window found for {name} ({pid})."))
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, name);
        Err("Closing apps from PC Care is Windows-only.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::stats::{BatteryInfo, DiskInfo};

    #[test]
    fn care_alerts_and_protected_processes() {
        let stats = SystemStats {
            cpu_percent: 12.0,
            memory_used_gb: 14.5,
            memory_total_gb: 16.0,
            memory_percent: 90.6,
            net_down_bps: 0.0,
            net_up_bps: 0.0,
            disks: vec![DiskInfo {
                mount: "C:\\".into(),
                name: "OS".into(),
                free_gb: 8.0,
                total_gb: 200.0,
                used_percent: 96.0,
            }],
            battery: Some(BatteryInfo {
                present: true,
                percent: 15,
                is_charging: false,
                remaining_minutes: Some(25),
            }),
            uptime_seconds: 3600,
            user_idle_seconds: 0,
        };
        let alerts = compute_alerts(&stats, 2500.0);
        assert_eq!(alerts.len(), 4);
        assert!(format_summary(&stats, &alerts).contains("4 alerts"));

        assert!(is_protected_process("explorer.exe"));
        assert!(is_protected_process("svchost.exe"));
        assert!(is_protected_process("coucou.exe"));
        assert!(!is_protected_process("chrome.exe"));
        assert!(!is_protected_process("notepad.exe"));
    }
}

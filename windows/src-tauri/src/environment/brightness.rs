//! Screen brightness reader & setter: DDC/CI physical monitors first,
//! falling back to WMI `WmiMonitorBrightness` for internal laptop displays.
//!
//! Uses a coalescing background worker so dragging the brightness slider never
//! blocks the Tauri UI thread or spawns a PowerShell storm.

#[cfg(target_os = "windows")]
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

#[cfg(target_os = "windows")]
static PENDING_PERCENT: AtomicI32 = AtomicI32::new(-1);
#[cfg(target_os = "windows")]
static WORKER_RUNNING: AtomicBool = AtomicBool::new(false);

pub fn read_sync() -> Option<u32> {
    #[cfg(target_os = "windows")]
    {
        win_impl::get_ddc_brightness().or_else(win_impl::get_wmi_brightness)
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

#[tauri::command]
pub async fn get_brightness() -> Option<u32> {
    tauri::async_runtime::spawn_blocking(read_sync)
        .await
        .ok()
        .flatten()
}

#[tauri::command]
pub fn set_brightness(percent: u32) -> bool {
    let clamped = percent.clamp(0, 100);
    #[cfg(target_os = "windows")]
    {
        PENDING_PERCENT.store(clamped as i32, Ordering::SeqCst);
        if WORKER_RUNNING
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            std::thread::Builder::new()
                .name("coucou-brightness".into())
                .spawn(|| {
                    loop {
                        let val = PENDING_PERCENT.swap(-1, Ordering::SeqCst);
                        if val < 0 {
                            WORKER_RUNNING.store(false, Ordering::SeqCst);
                            // Re-check once in case a write raced with resetting the flag.
                            if PENDING_PERCENT.load(Ordering::SeqCst) >= 0
                                && WORKER_RUNNING
                                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                                    .is_ok()
                            {
                                continue;
                            }
                            break;
                        }
                        let target = val as u32;
                        let _ = win_impl::set_ddc_brightness(target)
                            || win_impl::set_wmi_brightness(target);
                    }
                })
                .ok();
        }
        true
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = clamped;
        false
    }
}

#[cfg(target_os = "windows")]
mod win_impl {
    use std::process::Command;
    use windows::core::BOOL;
    use windows::Win32::Devices::Display::{
        DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
        GetPhysicalMonitorsFromHMONITOR, SetMonitorBrightness, PHYSICAL_MONITOR,
    };
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};

    use crate::platform::no_console;

    unsafe extern "system" fn collect_hmonitors(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let vec = &mut *(data.0 as *mut Vec<HMONITOR>);
        vec.push(hmon);
        BOOL(1)
    }

    fn all_monitors() -> Vec<HMONITOR> {
        let mut mons = Vec::new();
        let ptr = &mut mons as *mut Vec<HMONITOR> as isize;
        unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(collect_hmonitors), LPARAM(ptr));
        }
        mons
    }

    pub fn get_ddc_brightness() -> Option<u32> {
        for hmon in all_monitors() {
            let mut count = 0u32;
            if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) }.is_err()
                || count == 0
            {
                continue;
            }
            let mut phys = vec![PHYSICAL_MONITOR::default(); count as usize];
            if unsafe { GetPhysicalMonitorsFromHMONITOR(hmon, &mut phys) }.is_err() {
                continue;
            }
            let mut found = None;
            for p in &phys {
                let (mut min_b, mut cur_b, mut max_b) = (0u32, 0u32, 0u32);
                if unsafe { GetMonitorBrightness(p.hPhysicalMonitor, &mut min_b, &mut cur_b, &mut max_b) }
                    != 0
                    && max_b > min_b
                {
                    let pct = ((cur_b - min_b) * 100) / (max_b - min_b);
                    found = Some(pct.min(100));
                    break;
                }
            }
            unsafe {
                let _ = DestroyPhysicalMonitors(&phys);
            }
            if found.is_some() {
                return found;
            }
        }
        None
    }

    pub fn set_ddc_brightness(percent: u32) -> bool {
        let mut any = false;
        for hmon in all_monitors() {
            let mut count = 0u32;
            if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) }.is_err()
                || count == 0
            {
                continue;
            }
            let mut phys = vec![PHYSICAL_MONITOR::default(); count as usize];
            if unsafe { GetPhysicalMonitorsFromHMONITOR(hmon, &mut phys) }.is_err() {
                continue;
            }
            for p in &phys {
                let (mut min_b, mut cur_b, mut max_b) = (0u32, 0u32, 0u32);
                if unsafe { GetMonitorBrightness(p.hPhysicalMonitor, &mut min_b, &mut cur_b, &mut max_b) }
                    != 0
                    && max_b > min_b
                {
                    let raw = min_b + ((percent * (max_b - min_b)) / 100);
                    if unsafe { SetMonitorBrightness(p.hPhysicalMonitor, raw) } != 0 {
                        any = true;
                    }
                }
            }
            unsafe {
                let _ = DestroyPhysicalMonitors(&phys);
            }
        }
        any
    }

    pub fn get_wmi_brightness() -> Option<u32> {
        let mut cmd = Command::new("powershell.exe");
        no_console(&mut cmd);
        let out = cmd
            .args([
                "-NoProfile",
                "-Command",
                "(Get-WmiObject -Namespace root/WMI -Class WmiMonitorBrightness | Select-Object -First 1 -ExpandProperty CurrentBrightness)",
            ])
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout).trim().parse::<u32>().ok()
    }

    pub fn set_wmi_brightness(percent: u32) -> bool {
        let mut cmd = Command::new("powershell.exe");
        no_console(&mut cmd);
        let script = format!(
            "(Get-WmiObject -Namespace root/WMI -Class WmiMonitorBrightnessMethods | Select-Object -First 1).WmiSetBrightness(1,{percent})"
        );
        cmd.args(["-NoProfile", "-Command", &script])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

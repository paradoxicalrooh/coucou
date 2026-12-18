//! Physical takeover kill-switch, Balanced/Strict confirmation gating, and
//! Windows UAC/UIPI elevation boundary detection for desktop automation.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionRisk {
    Safe,
    NeedsConfirm,
}

static ABORTED: AtomicBool = AtomicBool::new(false);
static LAST_AGENT_POS: LazyLock<Mutex<Option<(i32, i32)>>> = LazyLock::new(|| Mutex::new(None));
static LAST_ESC_DOWN: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(|| Mutex::new(None));
static PENDING_CONFIRMS: LazyLock<Mutex<HashMap<u64, mpsc::Sender<bool>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_CONFIRM_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmRequest {
    pub id: u64,
    pub description: String,
    pub kind: String,
}

pub fn reset_abort() {
    ABORTED.store(false, Ordering::SeqCst);
    *LAST_AGENT_POS.lock().unwrap() = None;
}

pub fn abort() {
    ABORTED.store(true, Ordering::SeqCst);
}

pub fn is_aborted() -> bool {
    ABORTED.load(Ordering::SeqCst)
}

pub fn note_agent_cursor(x: i32, y: i32) {
    *LAST_AGENT_POS.lock().unwrap() = Some((x, y));
}

/// Checks if the user moved the physical mouse away (> 32 px) or pressed Esc twice.
pub fn check_physical_takeover() -> Option<&'static str> {
    if is_aborted() {
        return Some("Aborted by user stop signal.");
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            if let Some((ax, ay)) = *LAST_AGENT_POS.lock().unwrap() {
                if (pt.x - ax).abs() > 36 || (pt.y - ay).abs() > 36 {
                    ABORTED.store(true, Ordering::SeqCst);
                    return Some("Paused: physical mouse movement detected (user took control).");
                }
            }
        }
        let esc_down = unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } < 0;
        if esc_down {
            let mut last = LAST_ESC_DOWN.lock().unwrap();
            let now = Instant::now();
            if last.is_some_and(|t| now.duration_since(t) < Duration::from_millis(650)) {
                ABORTED.store(true, Ordering::SeqCst);
                return Some("Stopped: double-Esc emergency kill-switch triggered.");
            }
            *last = Some(now);
        }
    }
    None
}

/// Detects if the current foreground window runs elevated (Administrator / UAC).
pub fn is_foreground_elevated() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
        use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return true; // Secure desktop / UAC overlay
        }
        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 {
            return false;
        }
        let Ok(proc_h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
            // Access denied on higher-integrity system/admin process.
            return true;
        };
        let mut token = HANDLE::default();
        let elevated = if unsafe { OpenProcessToken(proc_h, TOKEN_QUERY, &mut token) }.is_ok() {
            let mut info = TOKEN_ELEVATION::default();
            let mut ret_len = 0u32;
            let ok = unsafe {
                GetTokenInformation(
                    token,
                    TokenElevation,
                    Some((&mut info as *mut TOKEN_ELEVATION).cast()),
                    std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                    &mut ret_len,
                )
            };
            let _ = unsafe { CloseHandle(token) };
            ok.is_ok() && info.TokenIsElevated != 0
        } else {
            true
        };
        let _ = unsafe { CloseHandle(proc_h) };
        elevated
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Returns `true` when the active foreground window is a sensitive shell/system/password target.
pub fn is_sensitive_window_title(title: &str) -> bool {
    let low = title.trim().to_lowercase();
    if low.is_empty() {
        return false;
    }
    if low == "run" || low.starts_with("run ") {
        return true;
    }
    const SENSITIVE: &[&str] = &[
        "command prompt",
        "powershell",
        "windows terminal",
        "cmd.exe",
        "registry editor",
        "regedit",
        "task manager",
        "1password",
        "bitwarden",
        "keepass",
        "password",
        "credential",
    ];
    SENSITIVE.iter().any(|s| low.contains(s))
}

/// Captures the current foreground HWND as an opaque integer so focus can be restored after confirmation.
pub fn capture_foreground_hwnd() -> isize {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        unsafe { GetForegroundWindow().0 as isize }
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Restores foreground focus to a previously captured HWND.
pub fn restore_foreground_hwnd(raw: isize) {
    #[cfg(windows)]
    {
        if raw == 0 {
            return;
        }
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
        let hwnd = HWND(raw as *mut core::ffi::c_void);
        let _ = unsafe { SetForegroundWindow(hwnd) };
    }
    #[cfg(not(windows))]
    let _ = raw;
}

/// Reads the foreground window's title for sensitive-context gating.
pub fn foreground_window_title() -> String {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW};
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 256];
        let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if len > 0 {
            return String::from_utf16_lossy(&buf[..len as usize]);
        }
        String::new()
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

/// Classifies an action under `mode` ("auto", "balanced", or "strict").
#[cfg(test)]
pub fn classify_action(mode: &str, kind: &str, keys: &[String]) -> ActionRisk {
    classify_action_in_context(mode, kind, keys, "")
}

/// Context-aware classification under `mode` ("auto", "balanced", or "strict").
pub fn classify_action_in_context(
    mode: &str,
    kind: &str,
    keys: &[String],
    foreground_title: &str,
) -> ActionRisk {
    let has = |needle: &str| keys.iter().any(|k| k.eq_ignore_ascii_case(needle));
    let dangerous_hotkey = (has("r") && has("win"))
        || (has("f4") && has("alt"))
        || (has("delete") && has("ctrl"))
        || (has("del") && has("ctrl"))
        || (has("delete") && has("shift"))
        || (has("del") && has("shift"))
        || (has("escape") && has("ctrl") && has("shift"))
        || (has("esc") && has("ctrl") && has("shift"));
    if dangerous_hotkey {
        return ActionRisk::NeedsConfirm;
    }
    if mode.eq_ignore_ascii_case("strict") {
        return ActionRisk::NeedsConfirm;
    }
    if mode.eq_ignore_ascii_case("auto") {
        if matches!(kind, "focus" | "scroll") {
            return ActionRisk::Safe;
        }
        if is_sensitive_window_title(foreground_title) {
            return ActionRisk::NeedsConfirm;
        }
        return ActionRisk::Safe;
    }
    // Balanced mode (default): focus/scroll auto-run; clicks, typing, and hotkeys require click confirm.
    match kind {
        "focus" | "scroll" => ActionRisk::Safe,
        _ => ActionRisk::NeedsConfirm,
    }
}

/// Emits an island confirmation card and blocks until a human clicks Allow/Deny (max 30 s).
pub fn wait_for_user_confirm(app: &AppHandle, kind: &str, description: &str) -> Result<bool, String> {
    let id = NEXT_CONFIRM_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel();
    PENDING_CONFIRMS.lock().unwrap().insert(id, tx);
    let payload = ConfirmRequest {
        id,
        description: description.to_string(),
        kind: kind.to_string(),
    };
    let _ = app.emit_to(crate::island::WINDOW_LABEL, "desktop-confirm-request", payload);
    let allowed = rx.recv_timeout(Duration::from_secs(30)).unwrap_or(false);
    PENDING_CONFIRMS.lock().unwrap().remove(&id);
    Ok(allowed)
}

pub fn resolve_confirm(id: u64, allow: bool) -> bool {
    if let Some(tx) = PENDING_CONFIRMS.lock().unwrap().remove(&id) {
        let _ = tx.send(allow);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balanced_vs_strict_vs_auto_classification() {
        assert_eq!(classify_action("balanced", "scroll", &[]), ActionRisk::Safe);
        assert_eq!(classify_action("balanced", "focus", &[]), ActionRisk::Safe);
        assert_eq!(classify_action("balanced", "click", &[]), ActionRisk::NeedsConfirm);
        assert_eq!(classify_action("balanced", "type", &[]), ActionRisk::NeedsConfirm);
        assert_eq!(classify_action("strict", "scroll", &[]), ActionRisk::NeedsConfirm);
        assert_eq!(
            classify_action("balanced", "hotkey", &["Alt".into(), "F4".into()]),
            ActionRisk::NeedsConfirm
        );

        // Auto mode runs normal browser/editor actions without prompting, while guarding risky hotkeys & terminals.
        assert_eq!(classify_action("auto", "type", &[]), ActionRisk::Safe);
        assert_eq!(classify_action("auto", "click", &[]), ActionRisk::Safe);
        assert_eq!(
            classify_action("auto", "hotkey", &["Win".into(), "M".into()]),
            ActionRisk::Safe
        );
        assert_eq!(
            classify_action("auto", "hotkey", &["Win".into(), "R".into()]),
            ActionRisk::NeedsConfirm
        );
        assert_eq!(
            classify_action_in_context("auto", "type", &[], "Windows PowerShell"),
            ActionRisk::NeedsConfirm
        );
        assert_eq!(
            classify_action_in_context("auto", "type", &[], "Run"),
            ActionRisk::NeedsConfirm
        );
        assert_eq!(
            classify_action_in_context("auto", "type", &[], "YouTube - Google Chrome"),
            ActionRisk::Safe
        );
    }
}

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
static LAST_USER_YIELD_UNTIL: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(|| Mutex::new(None));
static LAST_AGENT_INPUT_TICK: AtomicU64 = AtomicU64::new(0);
static LAST_ESC_DOWN: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(|| Mutex::new(None));
const USER_YIELD_COOLDOWN: Duration = Duration::from_secs(3);
static PENDING_CONFIRMS: LazyLock<Mutex<HashMap<u64, mpsc::Sender<bool>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_CONFIRM_ID: AtomicU64 = AtomicU64::new(1);
static REPEAT_GUARD: LazyLock<Mutex<RepeatGuard>> = LazyLock::new(|| Mutex::new(RepeatGuard::default()));
static PROGRESS_GUARD: LazyLock<Mutex<ProgressGuard>> = LazyLock::new(|| Mutex::new(ProgressGuard::default()));

const REPEAT_ACTION_LIMIT: usize = 4;
const NO_PROGRESS_LIMIT: u8 = 3;

#[derive(Debug, Default)]
pub struct RepeatGuard {
    last_sig: Option<String>,
    streak: usize,
}

impl RepeatGuard {
    pub fn record_and_blocks(&mut self, sig: &str) -> bool {
        if self.last_sig.as_deref() == Some(sig) {
            self.streak = self.streak.saturating_add(1);
        } else {
            self.last_sig = Some(sig.to_string());
            self.streak = 1;
        }
        self.streak >= REPEAT_ACTION_LIMIT
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Default)]
pub struct ProgressGuard {
    last_hash: Option<u64>,
    ineffective: u8,
}

impl ProgressGuard {
    pub fn record_after_hash(&mut self, before: u64, after: u64) -> bool {
        if before == after && self.last_hash == Some(after) {
            self.ineffective = self.ineffective.saturating_add(1);
        } else if before == after {
            self.ineffective = self.ineffective.saturating_add(1);
        } else {
            self.ineffective = 0;
        }
        self.last_hash = Some(after);
        self.ineffective >= NO_PROGRESS_LIMIT
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

pub fn check_repeat_guard(sig: &str) -> bool {
    REPEAT_GUARD.lock().unwrap().record_and_blocks(sig)
}

pub fn check_progress_guard(before: u64, after: u64) -> bool {
    PROGRESS_GUARD.lock().unwrap().record_after_hash(before, after)
}

/// Multilingual destructive button label check (ported from DeskDive `src/control/gate.rs`).
pub fn destructive(label: &str) -> bool {
    if label.trim().is_empty() {
        return false;
    }
    if [
        "删除", "刪除", "移除", "清空", "支付", "付款", "转账", "轉帳", "发送", "發送", "确认",
        "確認", "提交", "覆盖", "覆蓋", "购买", "購買", "授权", "授權", "削除", "送信", "支払",
        "購入", "삭제", "전송", "결제", "हटाएं", "मिटाएं", "भेजें", "भुगतान",
    ]
    .iter()
    .any(|word| label.contains(word))
    {
        return true;
    }
    label
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() || matches!(c, '\u{3400}'..='\u{9fff}'))
        .any(|word| {
            matches!(
                word,
                "delete"
                    | "remove"
                    | "trash"
                    | "erase"
                    | "send"
                    | "submit"
                    | "purchase"
                    | "buy"
                    | "pay"
                    | "checkout"
                    | "transfer"
                    | "overwrite"
                    | "uninstall"
                    | "format"
                    | "reset"
                    | "eliminar"
                    | "borrar"
                    | "enviar"
                    | "pagar"
                    | "supprimer"
                    | "effacer"
                    | "envoyer"
                    | "payer"
                    | "löschen"
                    | "senden"
                    | "bezahlen"
                    | "kaufen"
                    | "excluir"
                    | "apagar"
                    | "удалить"
                    | "отправить"
                    | "оплатить"
                    | "купить"
            )
        })
}

/// Detects destructive shell commands inside typed text (ported from DeskDive `src/control/gate.rs`).
pub fn shell_destructive(text: &str) -> bool {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .any(|word| {
            matches!(
                word,
                "rm" | "rmdir"
                    | "del"
                    | "erase"
                    | "shred"
                    | "unlink"
                    | "mkfs"
                    | "dd"
                    | "wipefs"
                    | "truncate"
                    | "chmod"
                    | "chown"
                    | "remove-item"
                    | "diskpart"
                    | "icacls"
            )
        })
}

/// True when the active window snapshot reports a focused/visible password input control.
pub fn is_focused_password_control() -> bool {
    let snap = super::desktop_control_snapshot();
    snap.nodes.iter().any(|n| n.is_password)
}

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
    *LAST_USER_YIELD_UNTIL.lock().unwrap() = None;
    REPEAT_GUARD.lock().unwrap().reset();
    PROGRESS_GUARD.lock().unwrap().reset();
}

/// Clears soft user-activity yield (called when the user verbally requests a new action).
pub fn clear_user_yield() {
    *LAST_USER_YIELD_UNTIL.lock().unwrap() = None;
    *LAST_AGENT_POS.lock().unwrap() = None;
}

/// Marks that the synthetic agent just sent input so Windows `GetLastInputInfo`
/// ignores Coucou's own clicks/keys when detecting physical user activity.
pub fn note_agent_input_now() {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::GetTickCount;
        LAST_AGENT_INPUT_TICK.store(unsafe { GetTickCount() } as u64, Ordering::Relaxed);
    }
}

/// Sets a soft 3-second yield window during which synthetic click/type actions
/// are skipped while Live voice listening & screen context remain active.
pub fn note_user_yield() {
    *LAST_USER_YIELD_UNTIL.lock().unwrap() = Some(Instant::now() + USER_YIELD_COOLDOWN);
}

#[cfg(test)]
pub fn yield_active_at(until: Option<Instant>, now: Instant) -> bool {
    until.is_some_and(|t| now < t)
}

/// Hard emergency kill-switch check (double-Esc or explicit Stop/Pause only).
/// Never pauses Live listening on ordinary mouse/keyboard browsing.
pub fn check_double_esc_abort() -> Option<&'static str> {
    if is_aborted() {
        return Some("Aborted by user stop signal.");
    }
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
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

/// Soft physical-input yield check for synthetic desktop actions (`click`, `type`,
/// `hotkey`, `scroll`). Keeps Live listening & screen context ON while blocking
/// only stray clicking/typing during active user mouse/keyboard use.
pub fn check_action_yield() -> Option<&'static str> {
    if is_aborted() {
        return Some("failed: Aborted by user stop signal.");
    }
    let now = Instant::now();
    if LAST_USER_YIELD_UNTIL.lock().unwrap().is_some_and(|t| now < t) {
        return Some("yielded: user is actively using mouse/keyboard — skipped click/type, still listening.");
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::System::SystemInformation::GetTickCount;
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            if let Some((ax, ay)) = *LAST_AGENT_POS.lock().unwrap() {
                if (pt.x - ax).abs() > 36 || (pt.y - ay).abs() > 36 {
                    note_user_yield();
                    return Some("yielded: user moved the mouse — skipped click/type, still listening.");
                }
            }
        }
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if unsafe { GetLastInputInfo(&mut lii) }.as_bool() {
            let now_tick = unsafe { GetTickCount() };
            let last_agent = LAST_AGENT_INPUT_TICK.load(Ordering::Relaxed) as u32;
            let age_ms = now_tick.wrapping_sub(lii.dwTime);
            // Only treat as physical user activity if input happened within 1500 ms
            // and strictly AFTER Coucou's own last synthetic input (> 250 ms gap).
            if age_ms < 1500 && lii.dwTime.wrapping_sub(last_agent) > 250 {
                note_user_yield();
                return Some("yielded: user is actively typing/moving mouse — skipped click/type, still listening.");
            }
        }
    }
    None
}

pub fn abort() {
    ABORTED.store(true, Ordering::SeqCst);
}

pub fn is_aborted() -> bool {
    ABORTED.load(Ordering::SeqCst)
}

/// Note agent input tick right before dispatching a click/key/type.
pub fn note_agent_cursor(x: i32, y: i32) {
    *LAST_AGENT_POS.lock().unwrap() = Some((x, y));
    note_agent_input_now();
}

/// Clears the last synthetic cursor position (used after user clicks Allow so moving
/// the mouse to click Coucou's own card never triggers a false takeover abort).
pub fn clear_agent_cursor() {
    *LAST_AGENT_POS.lock().unwrap() = None;
}

pub fn has_pending_confirm() -> bool {
    !PENDING_CONFIRMS.lock().unwrap().is_empty()
}

/// Parses unambiguous spoken yes/no confirmations in English & Hindi/Hinglish.
pub fn parse_voice_confirmation(text: &str) -> Option<bool> {
    let clean = text
        .trim()
        .trim_matches(|c: char| matches!(c, '.' | '!' | '?' | ',' | '।' | '"'))
        .to_lowercase();
    if clean.is_empty() {
        return None;
    }
    let yes = matches!(
        clean.as_str(),
        "yes" | "yeah" | "yep" | "allow" | "approve" | "confirm" | "proceed" | "go ahead"
            | "do it" | "ok" | "okay" | "sure" | "haan" | "ha" | "han" | "हाँ" | "हां" | "करो" | "ठीक है"
    );
    if yes {
        return Some(true);
    }
    let no = matches!(
        clean.as_str(),
        "no" | "nope" | "deny" | "cancel" | "abort" | "stop" | "don't" | "dont"
            | "nahi" | "nahin" | "mat karo" | "नहीं" | "रुको" | "रद्द"
    );
    if no {
        return Some(false);
    }
    None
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

/// DeskDive-style `Calm` 300 ms pre-click guard:
/// waits briefly before synthetic clicks and aborts cleanly if the user nudges the mouse
/// past `deadband_px` or triggers abort / pause.
pub fn wait_calm_guard(wait_ms: u64, deadband_px: i32) -> Result<(), String> {
    if is_aborted() {
        return Err("Cancelled by user safety takeover.".into());
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

        let mut start = POINT::default();
        let has_start = unsafe { GetCursorPos(&mut start) }.is_ok();
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        while Instant::now() < deadline {
            if is_aborted() {
                return Err("Cancelled by user safety takeover.".into());
            }
            if has_start {
                let mut now = POINT::default();
                if unsafe { GetCursorPos(&mut now) }.is_ok() {
                    let dx = (now.x - start.x).abs();
                    let dy = (now.y - start.y).abs();
                    if dx > deadband_px || dy > deadband_px {
                        return Err("Click cancelled: physical mouse movement detected during Calm guard.".into());
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (wait_ms, deadband_px);
    }
    Ok(())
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
        use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
        };
        let target = HWND(raw as *mut core::ffi::c_void);
        unsafe {
            let cur_fg = GetForegroundWindow();
            let fg_tid = if !cur_fg.0.is_null() {
                GetWindowThreadProcessId(cur_fg, None)
            } else {
                0
            };
            let this_tid = GetCurrentThreadId();
            let attached = fg_tid != 0 && fg_tid != this_tid && AttachThreadInput(this_tid, fg_tid, true).as_bool();
            let _ = SetForegroundWindow(target);
            if attached {
                let _ = AttachThreadInput(this_tid, fg_tid, false);
            }
        }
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
    classify_action_full(mode, kind, keys, foreground_title, "", "", false)
}

/// Full DeskDive-style action classification checking dangerous hotkeys, sensitive windows,
/// password inputs, destructive button labels, and destructive shell text.
pub fn classify_action_full(
    mode: &str,
    kind: &str,
    keys: &[String],
    foreground_title: &str,
    target_label: &str,
    typed_text: &str,
    password_field_present: bool,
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
    if matches!(kind, "click" | "double_click" | "right_click") && destructive(target_label) {
        return ActionRisk::NeedsConfirm;
    }
    if kind == "type" && (password_field_present || shell_destructive(typed_text)) {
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
        if allow {
            clear_agent_cursor();
            ABORTED.store(false, Ordering::SeqCst);
        }
        let _ = tx.send(allow);
        true
    } else {
        false
    }
}

pub fn resolve_latest_confirm(allow: bool) -> Option<u64> {
    let key = PENDING_CONFIRMS.lock().unwrap().keys().copied().max();
    if let Some(id) = key {
        if resolve_confirm(id, allow) {
            return Some(id);
        }
    }
    None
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

    #[test]
    fn deskdive_guards_block_repeats_no_progress_destructive_and_passwords() {
        let mut rg = RepeatGuard::default();
        assert!(!rg.record_and_blocks("click:10:20"));
        assert!(!rg.record_and_blocks("click:10:20"));
        assert!(!rg.record_and_blocks("click:10:20"));
        assert!(rg.record_and_blocks("click:10:20"));

        let mut pg = ProgressGuard::default();
        assert!(!pg.record_after_hash(42, 42));
        assert!(!pg.record_after_hash(42, 42));
        assert!(pg.record_after_hash(42, 42));
        assert!(!pg.record_after_hash(42, 99));

        assert!(destructive("Delete account"));
        assert!(destructive("Send message"));
        assert!(destructive("Pay now"));
        assert!(destructive("भेजें"));
        assert!(!destructive("Play music"));

        assert!(shell_destructive("rm -rf /tmp/test"));
        assert!(!shell_destructive("hello youtube"));

        assert_eq!(
            classify_action_full("auto", "click", &[], "Chrome", "Delete forever", "", false),
            ActionRisk::NeedsConfirm
        );
        assert_eq!(
            classify_action_full("auto", "type", &[], "Chrome", "", "secret123", true),
            ActionRisk::NeedsConfirm
        );
        assert_eq!(
            classify_action_full("auto", "type", &[], "Chrome", "", "rm -rf foo", false),
            ActionRisk::NeedsConfirm
        );
    }

    #[test]
    fn voice_confirmation_parses_clear_yes_no_only() {
        assert_eq!(parse_voice_confirmation("Yes!"), Some(true));
        assert_eq!(parse_voice_confirmation("go ahead"), Some(true));
        assert_eq!(parse_voice_confirmation("हाँ"), Some(true));
        assert_eq!(parse_voice_confirmation("haan"), Some(true));
        assert_eq!(parse_voice_confirmation("no."), Some(false));
        assert_eq!(parse_voice_confirmation("cancel"), Some(false));
        assert_eq!(parse_voice_confirmation("नहीं"), Some(false));
        assert_eq!(parse_voice_confirmation("open youtube instead"), None);
    }

    #[test]
    fn soft_yield_expires_and_never_sets_global_abort() {
        reset_abort();
        let t0 = Instant::now();
        assert!(yield_active_at(Some(t0 + Duration::from_secs(3)), t0 + Duration::from_secs(1)));
        assert!(!yield_active_at(Some(t0 + Duration::from_secs(3)), t0 + Duration::from_secs(4)));
        note_user_yield();
        assert!(!is_aborted(), "soft yield must never trigger hard abort");
        assert!(check_action_yield().is_some_and(|m| m.starts_with("yielded:")));
        clear_user_yield();
        assert!(!is_aborted());
    }
}

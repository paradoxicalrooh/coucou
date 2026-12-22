//! DeskDive-style Safe Desktop Access (`desktop_ui_tree`, `desktop_screenshot`,
//! guarded `SendInput`, physical takeover kill-switch, and island Confirm Gate).

pub mod guard;
pub mod input;
pub mod ui_tree;

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::Shared;

/// Applies `WDA_EXCLUDEFROMCAPTURE` so Coucou's HUD windows stay invisible to
/// computer-vision screen captures when enabled.
pub fn sync_hud_exclusion(app: &AppHandle, exclude: bool) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
        };
        let affinity = if exclude { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
        for label in [crate::island::WINDOW_LABEL, crate::flow::pill::LABEL] {
            if let Some(win) = app.get_webview_window(label) {
                if let Ok(raw) = win.hwnd() {
                    let _ = unsafe { SetWindowDisplayAffinity(HWND(raw.0), affinity) };
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (app, exclude);
}

/// Captures a scaled PNG screenshot in memory (max 1024 px wide, never written to disk) and returns base64.
pub fn capture_png_base64() -> Option<String> {
    let (_, _, png) = crate::capture::screenshot::capture_screen_scaled_png_bytes(1024)?;
    Some(crate::claude::base64_for(&png))
}

/// Captures a scaled screenshot returning `(width, height, base64_png)`.
pub fn capture_scaled_png_base64(max_width: u32) -> Option<(u32, u32, String)> {
    let (w, h, png) = crate::capture::screenshot::capture_screen_scaled_png_bytes(max_width)?;
    Some((w, h, crate::claude::base64_for(&png)))
}

pub fn tool_ui_tree() -> (String, bool) {
    let snap = ui_tree::read_foreground_tree();
    let txt = serde_json::to_string(&snap).unwrap_or_else(|_| "{}".into());
    (txt, false)
}

pub fn tool_screenshot(app: &AppHandle) -> (String, bool) {
    let (text, _img, acted) = tool_screenshot_with_image(app);
    (text, acted)
}

/// Captures a compact scaled screenshot for multimodal LLM tool loops:
/// returns `(metadata_json, optional_base64_png, acted)` so callers never stuff
/// megabytes of raw base64 text inside a plain `"role": "tool"` string.
pub fn tool_screenshot_with_image(app: &AppHandle) -> (String, Option<String>, bool) {
    let settings = app
        .try_state::<Shared>()
        .map(|s| s.settings.lock().unwrap().clone())
        .unwrap_or_default();
    if !settings.desktop_control.enabled {
        return ("Desktop control is turned off in Settings → Computer & MCP.".into(), None, false);
    }
    let route = crate::voice::router::resolve_route_for(
        &settings,
        crate::voice::router::RouteRole::Control,
        "",
    );
    if route.limited_text_only {
        return ("Limited text-only mode active: screenshot capture is disabled.".into(), None, false);
    }
    match capture_scaled_png_base64(1024) {
        Some((w, h, b64)) => {
            let summary = json!({
                "captured": true,
                "width": w,
                "height": h,
                "mimeType": "image/png",
            });
            (summary.to_string(), Some(b64), false)
        }
        None => ("Could not capture screen.".into(), None, false),
    }
}

/// Converts normalized `[0.0, 1.0]` coordinates to virtual desktop physical pixels,
/// ensuring clicks land accurately at 100% / 125% / 150% DPI scaling.
pub fn normalized_to_physical(nx: f64, ny: f64, left: i32, top: i32, width: i32, height: i32) -> (i32, i32) {
    let w = width.max(1) as f64;
    let h = height.max(1) as f64;
    let x = left + (nx.clamp(0.0, 1.0) * (w - 1.0)).round() as i32;
    let y = top + (ny.clamp(0.0, 1.0) * (h - 1.0)).round() as i32;
    (x, y)
}

fn screen_bounds() -> (i32, i32, i32, i32) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN,
        };
        let w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1);
        let h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(1);
        (0, 0, w, h)
    }
    #[cfg(not(windows))]
    {
        (0, 0, 1920, 1080)
    }
}

fn resolve_coords(input: &Value) -> (i32, i32) {
    if let (Some(nx), Some(ny)) = (input.pointer("/point/x").and_then(Value::as_f64), input.pointer("/point/y").and_then(Value::as_f64)) {
        let (l, t, w, h) = screen_bounds();
        return normalized_to_physical(nx, ny, l, t, w, h);
    }
    (
        input["x"].as_i64().unwrap_or(0) as i32,
        input["y"].as_i64().unwrap_or(0) as i32,
    )
}

fn quick_state_hash() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    guard::foreground_window_title().hash(&mut h);
    let snap = desktop_control_snapshot();
    snap.nodes.len().hash(&mut h);
    for n in snap.nodes.iter().take(12) {
        n.name.hash(&mut h);
    }
    h.finish()
}

pub fn tool_action(app: &AppHandle, input: &Value) -> (String, bool) {
    let cfg = app
        .try_state::<Shared>()
        .map(|s| s.settings.lock().unwrap().desktop_control.clone())
        .unwrap_or_default();
    if !cfg.enabled {
        return ("Desktop control is disabled in Settings → Computer Control.".into(), false);
    }
    if crate::voice::is_session_paused() {
        return ("Paused by user (red square). Resume before executing desktop actions.".into(), false);
    }
    if let Some(why) = guard::check_physical_takeover() {
        return (why.into(), false);
    }
    if guard::is_foreground_elevated() {
        return (
            "The foreground window is elevated (Administrator / UAC). Please handle or grant permission manually."
                .into(),
            false,
        );
    }

    let kind = input["kind"].as_str().unwrap_or("");
    let keys: Vec<String> = input["keys"]
        .as_array()
        .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let (x, y) = resolve_coords(input);
    let target_label = input["target_label"].as_str().unwrap_or("");
    let typed_text = input["text"].as_str().unwrap_or("");

    let repeat_sig = format!("{kind}:{}:{}:{}:{typed_text}", x / 12, y / 12, keys.join("+"));
    if guard::check_repeat_guard(&repeat_sig) {
        return (
            "Paused by RepeatGuard: same desktop action requested 4 times in a row. Inspect the screen before retrying."
                .into(),
            false,
        );
    }

    let description = match kind {
        "click" | "double_click" | "right_click" => {
            if target_label.is_empty() {
                format!("{kind} at ({x}, {y})")
            } else {
                format!("{kind} \"{target_label}\" at ({x}, {y})")
            }
        }
        "drag" => format!("Drag to ({x}, {y})"),
        "type" => {
            let preview: String = typed_text.chars().take(60).collect();
            format!("Type \"{preview}\"")
        }
        "hotkey" => format!("Press {}", keys.join("+")),
        "scroll" => format!("Scroll delta {}", input["delta"].as_i64().unwrap_or(0)),
        "focus" => "Focus foreground window".into(),
        _ => return (format!("Unknown desktop action: {kind}"), false),
    };

    let prev_hwnd = guard::capture_foreground_hwnd();
    let fg_title = guard::foreground_window_title();
    let has_pw = kind == "type" && guard::is_focused_password_control();
    if guard::classify_action_full(
        &cfg.mode,
        kind,
        &keys,
        &fg_title,
        target_label,
        typed_text,
        has_pw,
    ) == guard::ActionRisk::NeedsConfirm
    {
        match guard::wait_for_user_confirm(app, kind, &description) {
            Ok(true) => {
                if matches!(kind, "type" | "hotkey" | "focus") {
                    guard::restore_foreground_hwnd(prev_hwnd);
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
            _ => return ("User cancelled or timed out on confirmation gate.".into(), false),
        }
    }

    let before_hash = quick_state_hash();
    let res = match kind {
        "click" | "double_click" | "right_click" => input::click_at(x, y, kind),
        "drag" => input::click_at(x, y, "click"),
        "type" => input::type_text(typed_text),
        "hotkey" => input::send_hotkey(&keys),
        "scroll" => input::scroll_at(input["delta"].as_i64().unwrap_or(-120) as i32),
        "focus" => Ok(()),
        _ => Err(format!("Unsupported action: {kind}")),
    };
    let after_hash = quick_state_hash();
    let stalled = guard::check_progress_guard(before_hash, after_hash);
    match res {
        Ok(()) if stalled => (
            format!("Executed: {description} (ProgressGuard: 3 actions with no visible window/focus change — inspect screen before continuing)"),
            true,
        ),
        Ok(()) => (format!("Executed: {description}"), true),
        Err(e) => (e, false),
    }
}

#[tauri::command]
pub fn desktop_control_abort() {
    guard::abort();
}

#[tauri::command]
pub fn desktop_control_reset() {
    guard::reset_abort();
}

#[tauri::command]
pub fn desktop_control_confirm(id: u64, allow: bool) -> bool {
    guard::resolve_confirm(id, allow)
}

#[tauri::command]
pub fn desktop_control_snapshot() -> ui_tree::UiSnapshot {
    ui_tree::read_foreground_tree()
}

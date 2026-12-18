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

/// Captures a PNG screenshot in memory (never written to disk) and returns base64.
pub fn capture_png_base64() -> Option<String> {
    let (_, _, png) = crate::capture::screenshot::capture_screen_png_bytes()?;
    Some(crate::claude::base64_for(&png))
}

pub fn tool_ui_tree() -> (String, bool) {
    let snap = ui_tree::read_foreground_tree();
    let txt = serde_json::to_string(&snap).unwrap_or_else(|_| "{}".into());
    (txt, false)
}

pub fn tool_screenshot(app: &AppHandle) -> (String, bool) {
    let settings = app
        .try_state::<Shared>()
        .map(|s| s.settings.lock().unwrap().clone())
        .unwrap_or_default();
    if !settings.desktop_control.enabled {
        return ("Desktop control is turned off in Settings → Computer Control.".into(), false);
    }
    let route = crate::voice::router::resolve_route_for(
        &settings,
        crate::voice::router::RouteRole::Control,
        "",
    );
    if route.limited_text_only {
        return ("Limited text-only mode active: screenshot capture is disabled.".into(), false);
    }
    match crate::capture::screenshot::capture_screen_png_bytes() {
        Some((w, h, png)) => {
            let summary = json!({
                "width": w,
                "height": h,
                "bytes": png.len(),
                "pngBase64PreviewBytes": crate::claude::base64_for(&png[..png.len().min(64)]),
            });
            (summary.to_string(), false)
        }
        None => ("Could not capture screen.".into(), false),
    }
}

pub fn tool_action(app: &AppHandle, input: &Value) -> (String, bool) {
    let cfg = app
        .try_state::<Shared>()
        .map(|s| s.settings.lock().unwrap().desktop_control.clone())
        .unwrap_or_default();
    if !cfg.enabled {
        return ("Desktop control is disabled in Settings → Computer Control.".into(), false);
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

    let description = match kind {
        "click" | "double_click" | "right_click" => format!(
            "{kind} at ({}, {})",
            input["x"].as_i64().unwrap_or(0),
            input["y"].as_i64().unwrap_or(0)
        ),
        "type" => {
            let preview: String = input["text"].as_str().unwrap_or("").chars().take(60).collect();
            format!("Type \"{preview}\"")
        }
        "hotkey" => format!("Press {}", keys.join("+")),
        "scroll" => format!("Scroll delta {}", input["delta"].as_i64().unwrap_or(0)),
        "focus" => "Focus foreground window".into(),
        _ => return (format!("Unknown desktop action: {kind}"), false),
    };

    let prev_hwnd = guard::capture_foreground_hwnd();
    let fg_title = guard::foreground_window_title();
    if guard::classify_action_in_context(&cfg.mode, kind, &keys, &fg_title)
        == guard::ActionRisk::NeedsConfirm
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

    let res = match kind {
        "click" | "double_click" | "right_click" => {
            let x = input["x"].as_i64().unwrap_or(0) as i32;
            let y = input["y"].as_i64().unwrap_or(0) as i32;
            input::click_at(x, y, kind)
        }
        "type" => input::type_text(input["text"].as_str().unwrap_or("")),
        "hotkey" => input::send_hotkey(&keys),
        "scroll" => input::scroll_at(input["delta"].as_i64().unwrap_or(-120) as i32),
        "focus" => Ok(()),
        _ => Err(format!("Unsupported action: {kind}")),
    };
    match res {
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

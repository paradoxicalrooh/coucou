//! DeskDive-style Safe Desktop Access (`desktop_ui_tree`, `desktop_screenshot`,
//! guarded `SendInput`, physical takeover kill-switch, and island Confirm Gate).

pub mod context;
pub mod guard;
pub mod input;
pub mod ui_tree;

use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::Shared;

struct InspectRecord {
    hwnd: isize,
    at: Instant,
}

struct BlindClickRecord {
    x: i32,
    y: i32,
    digest: [u8; 256],
}

static LAST_INSPECT: LazyLock<Mutex<Option<InspectRecord>>> = LazyLock::new(|| Mutex::new(None));
static LAST_BLIND_CLICK: LazyLock<Mutex<Option<BlindClickRecord>>> =
    LazyLock::new(|| Mutex::new(None));

const INSPECT_TTL: Duration = Duration::from_secs(10);

fn check_inspect_before_point_guard(cur_hwnd: isize, now: Instant) -> Result<(), String> {
    let guard = LAST_INSPECT.lock().unwrap();
    let Some(rec) = guard.as_ref() else {
        return Err(
            "failed: Call inspect before clicking by raw coordinates. Inspect paints numbered Set-of-Marks boxes so you can pass click(id=\"eN\")."
                .into(),
        );
    };
    if rec.hwnd != 0 && cur_hwnd != 0 && rec.hwnd != cur_hwnd {
        return Err(
            "failed: Foreground window changed since last inspect — call inspect first and pick click(id=\"eN\")."
                .into(),
        );
    }
    if now.saturating_duration_since(rec.at) > INSPECT_TTL {
        return Err(
            "failed: Last inspect is older than 10 seconds — call inspect first so you click fresh Set-of-Marks IDs."
                .into(),
        );
    }
    Ok(())
}

fn check_duplicate_blind_click(x: i32, y: i32, cur_digest: &[u8; 256]) -> Result<(), String> {
    let guard = LAST_BLIND_CLICK.lock().unwrap();
    if let Some(prev) = guard.as_ref() {
        let same_spot = (prev.x - x).abs() <= 24 && (prev.y - y).abs() <= 24;
        let same_screen = crate::capture::screenshot::frame_diff_score(&prev.digest, cur_digest) < 1.5;
        if same_spot && same_screen {
            return Err(
                "failed: Blocked duplicate raw point click at the same spot on an unchanged screen — call inspect and click by id=\"eN\" or choose a different target."
                    .into(),
            );
        }
    }
    Ok(())
}

fn current_frame_digest() -> Option<[u8; 256]> {
    let (_, sw, sh, rgba) = crate::capture::screenshot::capture_screen_rgba_with_rect()?;
    Some(crate::capture::screenshot::perceptual_digest_16x16(&rgba, sw, sh))
}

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
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
        };
        let x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let w = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1);
        let h = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(1);
        (x, y, w, h)
    }
    #[cfg(not(windows))]
    {
        (0, 0, 1920, 1080)
    }
}

/// Validates normalized coordinates strictly in `[0.0, 1.0]` (matches DeskDive's
/// rejection of raw pixel coordinates so the model self-corrects immediately).
pub fn validate_normalized_point(nx: f64, ny: f64) -> Result<(), String> {
    if !nx.is_finite() || !ny.is_finite() || !(0.0..=1.0).contains(&nx) || !(0.0..=1.0).contains(&ny) {
        return Err(
            "failed: Invalid model response: point.x and point.y must be in [0,1]. Express x and y as fractions of screen width and height (never pixels or [0,1000])."
                .into(),
        );
    }
    Ok(())
}

fn resolve_coords(input: &Value, require_point: bool) -> Result<(i32, i32), String> {
    if let (Some(nx), Some(ny)) = (
        input.pointer("/point/x").and_then(Value::as_f64),
        input.pointer("/point/y").and_then(Value::as_f64),
    ) {
        validate_normalized_point(nx, ny)?;
        let (l, t, w, h) = screen_bounds();
        return Ok(normalized_to_physical(nx, ny, l, t, w, h));
    }
    if let (Some(rx), Some(ry)) = (input["x"].as_f64(), input["y"].as_f64()) {
        if rx > 1.0 || ry > 1.0 || rx < 0.0 || ry < 0.0 {
            return Err(
                "failed: Invalid model response: use normalized point {x,y} in [0,1] from top-left (0,0) to bottom-right (1,1) — never raw pixels or [0,1000]."
                    .into(),
            );
        }
        let (l, t, w, h) = screen_bounds();
        return Ok(normalized_to_physical(rx, ry, l, t, w, h));
    }
    if require_point {
        return Err(
            "failed: Missing normalized point {x,y} in [0,1]. Call desktop_inspect first to locate the target."
                .into(),
        );
    }
    Ok((0, 0))
}

/// Captures a compact realtime JPEG screenshot (<= 256 KB base64) for Live WebSockets.
pub fn capture_realtime_jpeg_base64() -> Option<(&'static str, String)> {
    crate::capture::screenshot::capture_screen_realtime_jpeg_base64(1280, 256 * 1024)
}

/// Converts DeskDive-style whole wheel ticks (-20..20) to Windows `MOUSEEVENTF_WHEEL` delta
/// while passing larger raw Win32 deltas through unchanged.
pub fn scroll_ticks_to_wheel_delta(delta: i32) -> i32 {
    if delta == 0 {
        return -360; // sensible default: 3 ticks down
    }
    if delta.abs() <= 20 {
        delta * 120
    } else {
        delta
    }
}

/// Fast `< 0.1 ms` foreground state hash (HWND + title only, replacing slow double UIA walks).
fn quick_state_hash() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    guard::capture_foreground_hwnd().hash(&mut h);
    guard::foreground_window_title().hash(&mut h);
    h.finish()
}

/// Single-capture inspect tool for Live: reads viewport-ranked UI Automation elements
/// (`e1`, `e2`, ...), paints numbered Set-of-Marks boxes + subtle `0.1`..`0.9` edge ticks
/// directly onto ONE WIC JPEG (`<= 256 KB`), and caches `LAST_INSPECT` for point guarding.
pub fn tool_inspect(app: &AppHandle) -> (String, Option<(&'static str, String)>, bool) {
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
    let snap = ui_tree::read_foreground_tree();
    *LAST_INSPECT.lock().unwrap() = Some(InspectRecord {
        hwnd: snap.window_hwnd,
        at: Instant::now(),
    });
    let elements = snap.compact_elements(80);
    let frame = if route.limited_text_only {
        None
    } else {
        crate::capture::screenshot::capture_screen_rgba_with_rect().and_then(|(rect, sw, sh, mut rgba)| {
            let marks: Vec<(u32, i32, i32, i32, i32)> = snap
                .nodes
                .iter()
                .take(80)
                .enumerate()
                .map(|(i, n)| ((i + 1) as u32, n.rect.0, n.rect.1, n.rect.2, n.rect.3))
                .collect();
            crate::capture::screenshot::overlay_som_marks(&mut rgba, sw, sh, &marks, rect);
            crate::capture::screenshot::overlay_edge_grid(&mut rgba, sw, sh);
            crate::capture::screenshot::encode_rgba_realtime_jpeg_base64(sw, sh, &rgba, 1280, 256 * 1024)
        })
    };
    let note = if frame.is_some() {
        "Numbered boxes painted on the attached screenshot match e1..eN below. Pass click(id=\"eN\") — NEVER guess pixel coordinates."
    } else if route.limited_text_only {
        "Limited text-only mode active: screenshot capture is disabled."
    } else {
        "Screenshot capture unavailable."
    };
    let out = if elements.is_empty() {
        format!("Window: \"{}\"\nelevated: {}\nNo UI Automation controls reported.\n{note}", snap.window_title, snap.elevated)
    } else {
        format!(
            "Window: \"{}\"\nelevated: {}\n{note}\nInteractive elements:\n{elements}",
            snap.window_title, snap.elevated
        )
    };
    (out, frame, false)
}

/// Non-clicking hover tool: moves cursor to `id` or normalized `point`, reports the real
/// UI Automation control underneath, and returns a zoomed 480x320 reticle crop to verify aim.
pub fn tool_hover(app: &AppHandle, input: &Value) -> (String, Option<(&'static str, String)>, bool) {
    let cfg = app
        .try_state::<Shared>()
        .map(|s| s.settings.lock().unwrap().desktop_control.clone())
        .unwrap_or_default();
    if !cfg.enabled {
        return ("Desktop control is disabled in Settings → Computer & MCP.".into(), None, false);
    }
    if crate::voice::is_session_paused() {
        return ("Paused by user (red square). Resume before moving the mouse.".into(), None, false);
    }
    if let Some(why) = guard::check_action_yield() {
        return (why.into(), None, false);
    }
    let elem_id = input["id"]
        .as_str()
        .or_else(|| input["element_id"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (x, y, src_label) = if let Some(id) = elem_id {
        match ui_tree::resolve_element_id(id) {
            Ok(node) => (node.center_x, node.center_y, format!("{id} \"{}\"", node.name)),
            Err(err) => return (err, None, false),
        }
    } else {
        match resolve_coords(input, true) {
            Ok((px, py)) => (px, py, format!("point ({px}, {py})")),
            Err(err) => return (err, None, false),
        }
    };
    if let Err(err) = input::move_mouse(x, y) {
        return (format!("failed: {err}"), None, false);
    }
    let actual = ui_tree::element_at_point(x, y)
        .map(|(n, k)| format!("[{k}] \"{n}\""))
        .unwrap_or_else(|| "unknown control".into());
    let crop = crate::capture::screenshot::capture_screen_rgba_with_rect().and_then(|(rect, sw, sh, rgba)| {
        let (cw, ch, buf) =
            crate::capture::screenshot::crop_with_reticle(&rgba, sw, sh, x - rect.0, y - rect.1, 480, 320);
        crate::capture::screenshot::encode_rgba_realtime_jpeg_base64(cw, ch, &buf, 480, 128 * 1024)
    });
    (
        format!("executed: hovered {src_label} at ({x}, {y}) — actual element under cursor: {actual}. Reticle crop attached."),
        crop,
        true,
    )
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
    if let Some(why) = guard::check_action_yield() {
        return (why.into(), false);
    }
    if guard::is_foreground_elevated() {
        return (
            "failed: The foreground window is elevated (Administrator / UAC). Please handle or grant permission manually."
                .into(),
            false,
        );
    }

    let kind = input["kind"].as_str().unwrap_or("");
    let keys: Vec<String> = input["keys"]
        .as_array()
        .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let elem_id = input["id"]
        .as_str()
        .or_else(|| input["element_id"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let needs_point = matches!(kind, "click" | "double_click" | "right_click" | "drag");
    let model_label = input["target_label"]
        .as_str()
        .or_else(|| input["label"].as_str())
        .unwrap_or("")
        .to_string();
    let mut resolved_label = model_label.clone();
    let mut used_raw_point = false;
    let prev_hwnd = guard::capture_foreground_hwnd();
    let (x, y) = if needs_point {
        if let Some(id) = elem_id {
            match ui_tree::resolve_element_id(id) {
                Ok(node) => {
                    if !node.name.is_empty() {
                        resolved_label = node.name.clone();
                    }
                    (node.center_x, node.center_y)
                }
                Err(err) => return (err, false),
            }
        } else {
            if let Err(err) = check_inspect_before_point_guard(prev_hwnd, Instant::now()) {
                return (err, false);
            }
            used_raw_point = true;
            match resolve_coords(input, true) {
                Ok(pt) => pt,
                Err(err) => return (err, false),
            }
        }
    } else {
        (0, 0)
    };
    let actual_under_cursor = if needs_point && used_raw_point {
        ui_tree::element_at_point(x, y)
    } else {
        None
    };
    if let Some((ref real_name, ref real_kind)) = actual_under_cursor {
        resolved_label = if real_name.is_empty() {
            format!("[{real_kind}]")
        } else {
            format!("{real_name} [{real_kind}]")
        };
    }
    let target_label = resolved_label.as_str();
    let typed_text = input["text"].as_str().unwrap_or("");

    let before_digest = if matches!(kind, "click" | "double_click" | "right_click" | "hotkey" | "drag") {
        current_frame_digest()
    } else {
        None
    };
    if used_raw_point {
        if let Some(ref bd) = before_digest {
            if let Err(err) = check_duplicate_blind_click(x, y, bd) {
                return (err, false);
            }
        }
    }

    let repeat_sig = format!("{kind}:{}:{}:{}:{typed_text}", x / 12, y / 12, keys.join("+"));
    if guard::check_repeat_guard(&repeat_sig) {
        return (
            "Paused by RepeatGuard: same desktop action requested 4 times in a row. Inspect the screen before retrying."
                .into(),
            false,
        );
    }

    let mismatch_note = if used_raw_point && !model_label.trim().is_empty() {
        if let Some((ref real_name, _)) = actual_under_cursor {
            if !real_name.is_empty()
                && !real_name.to_ascii_lowercase().contains(&model_label.trim().to_ascii_lowercase())
                && !model_label.trim().to_ascii_lowercase().contains(&real_name.to_ascii_lowercase())
            {
                format!(" (note: actual element differs from requested \"{model_label}\")")
            } else {
                String::new()
            }
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    let description = match kind {
        "click" | "double_click" | "right_click" => {
            if target_label.is_empty() {
                format!("{kind} at ({x}, {y}){mismatch_note}")
            } else {
                format!("{kind} \"{target_label}\" at ({x}, {y}){mismatch_note}")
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
        "click" | "double_click" | "right_click" => {
            if cfg.calm_pacing {
                if let Err(why) = guard::wait_calm_guard(300, 6) {
                    return (why, false);
                }
            }
            input::click_at(x, y, kind)
        }
        "drag" => {
            if cfg.calm_pacing {
                if let Err(why) = guard::wait_calm_guard(300, 6) {
                    return (why, false);
                }
            }
            input::click_at(x, y, "click")
        }
        "type" => input::type_text(typed_text),
        "hotkey" => input::send_hotkey(&keys),
        "scroll" => input::scroll_at(scroll_ticks_to_wheel_delta(
            input["delta"].as_i64().unwrap_or(-3) as i32,
        )),
        "focus" => Ok(()),
        _ => Err(format!("Unsupported action: {kind}")),
    };
    if res.is_ok() && matches!(kind, "click" | "double_click" | "right_click" | "hotkey") {
        std::thread::sleep(Duration::from_millis(350));
    }
    let after_hash = quick_state_hash();
    let after_digest = if res.is_ok() && before_digest.is_some() {
        current_frame_digest()
    } else {
        None
    };
    let visual_delta = match (before_digest.as_ref(), after_digest.as_ref()) {
        (Some(b), Some(a)) => crate::capture::screenshot::frame_diff_score(b, a),
        _ => 0.0,
    };
    let visually_changed = visual_delta >= 2.0;
    let state_changed = before_hash != after_hash || visually_changed;
    let stalled = guard::check_progress_guard(
        before_hash,
        if visually_changed { after_hash.wrapping_add(1) } else { after_hash },
    );
    if used_raw_point && res.is_ok() {
        if state_changed {
            *LAST_BLIND_CLICK.lock().unwrap() = None;
        } else if let Some(bd) = before_digest {
            *LAST_BLIND_CLICK.lock().unwrap() = Some(BlindClickRecord { x, y, digest: bd });
        }
    }
    match res {
        Ok(()) if stalled => (
            format!("applied_unverified: {description} (ProgressGuard: 3 actions with no visible change — call inspect before continuing)"),
            true,
        ),
        Ok(()) if !state_changed && matches!(kind, "hotkey" | "click" | "double_click" | "right_click") => (
            format!("applied_unverified: {description} (screen and window unchanged — call inspect and check screenshot before claiming success)"),
            true,
        ),
        Ok(()) if state_changed && matches!(kind, "hotkey" | "click" | "double_click" | "right_click" | "drag") => (
            format!(
                "verified: {description} ({})",
                if before_hash != after_hash {
                    "foreground window changed"
                } else {
                    "screen updated"
                }
            ),
            true,
        ),
        Ok(()) => (format!("executed: {description}"), true),
        Err(e) => (format!("failed: {e}"), false),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_ticks_convert_cleanly_to_wheel_delta() {
        assert_eq!(scroll_ticks_to_wheel_delta(0), -360);
        assert_eq!(scroll_ticks_to_wheel_delta(-5), -600);
        assert_eq!(scroll_ticks_to_wheel_delta(3), 360);
        assert_eq!(scroll_ticks_to_wheel_delta(-120), -120);
    }

    #[test]
    fn normalized_point_validation_strictly_rejects_pixels() {
        assert!(validate_normalized_point(0.5, 0.98).is_ok());
        assert!(validate_normalized_point(0.0, 1.0).is_ok());
        let err = validate_normalized_point(250.0, 400.0).unwrap_err();
        assert!(err.contains("[0,1]"), "{err}");
        assert!(validate_normalized_point(0.5, 1.2).is_err());
        assert!(validate_normalized_point(-0.1, 0.5).is_err());
        assert!(resolve_coords(&json!({ "x": 518, "y": 975 }), true).is_err());
        assert!(resolve_coords(&json!({ "point": { "x": 0.4, "y": 0.6 } }), true).is_ok());
        assert!(resolve_coords(&json!({}), true).is_err());
    }

    #[test]
    fn inspect_before_point_and_duplicate_blind_click_guards_work() {
        *LAST_INSPECT.lock().unwrap() = None;
        assert!(check_inspect_before_point_guard(10, Instant::now()).is_err());
        *LAST_INSPECT.lock().unwrap() = Some(InspectRecord { hwnd: 10, at: Instant::now() });
        assert!(check_inspect_before_point_guard(10, Instant::now()).is_ok());
        assert!(check_inspect_before_point_guard(20, Instant::now()).is_err());
        assert!(check_inspect_before_point_guard(10, Instant::now() + Duration::from_secs(12)).is_err());

        let d = [42u8; 256];
        *LAST_BLIND_CLICK.lock().unwrap() = Some(BlindClickRecord { x: 500, y: 700, digest: d });
        assert!(check_duplicate_blind_click(510, 712, &d).is_err());
        assert!(check_duplicate_blind_click(800, 700, &d).is_ok());
        let mut d2 = d;
        d2.iter_mut().for_each(|v| *v = v.wrapping_add(20));
        assert!(check_duplicate_blind_click(510, 712, &d2).is_ok());
    }
}

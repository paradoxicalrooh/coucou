//! Bounded Windows `SendInput` keyboard & mouse helpers for Desktop Control.

pub fn click_at(x: i32, y: i32, kind: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
            MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
            MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
        };

        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let vw = (unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) } - 1).max(1);
        let vh = (unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) } - 1).max(1);

        let nx = (((x - vx) as i64 * 65535) / vw as i64).clamp(0, 65535) as i32;
        let ny = (((y - vy) as i64 * 65535) / vh as i64).clamp(0, 65535) as i32;

        let make_mouse = |flags| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: nx,
                    dy: ny,
                    mouseData: 0,
                    dwFlags: flags | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };

        flash_click_ripple(x, y);
        let mut inputs = vec![make_mouse(MOUSEEVENTF_MOVE)];
        match kind {
            "right_click" => {
                inputs.push(make_mouse(MOUSEEVENTF_RIGHTDOWN));
                inputs.push(make_mouse(MOUSEEVENTF_RIGHTUP));
            }
            "double_click" => {
                inputs.push(make_mouse(MOUSEEVENTF_LEFTDOWN));
                inputs.push(make_mouse(MOUSEEVENTF_LEFTUP));
                inputs.push(make_mouse(MOUSEEVENTF_LEFTDOWN));
                inputs.push(make_mouse(MOUSEEVENTF_LEFTUP));
            }
            _ => {
                inputs.push(make_mouse(MOUSEEVENTF_LEFTDOWN));
                inputs.push(make_mouse(MOUSEEVENTF_LEFTUP));
            }
        }
        super::guard::note_agent_cursor(x, y);
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent == 0 {
            return Err("SendInput rejected by Windows security boundary.".into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (x, y, kind);
        Err("Desktop input requires Windows.".into())
    }
}

/// Moves the mouse cursor to `(x, y)` without clicking (for `hover` visual verification).
pub fn move_mouse(x: i32, y: i32) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE,
            MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
        };
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let vw = (unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) } - 1).max(1);
        let vh = (unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) } - 1).max(1);
        let nx = (((x - vx) as i64 * 65535) / vw as i64).clamp(0, 65535) as i32;
        let ny = (((y - vy) as i64 * 65535) / vh as i64).clamp(0, 65535) as i32;
        let input = [INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: nx,
                    dy: ny,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }];
        flash_click_ripple(x, y);
        super::guard::note_agent_cursor(x, y);
        let sent = unsafe { SendInput(&input, std::mem::size_of::<INPUT>() as i32) };
        if sent == 0 {
            return Err("SendInput move rejected by Windows security boundary.".into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (x, y);
        Err("Desktop move requires Windows.".into())
    }
}

/// Flashes a tiny non-activating, click-through ring at `(x, y)` for 450 ms so the user
/// immediately sees where Coucou aimed/clicked without stealing focus.
#[cfg(windows)]
pub fn flash_click_ripple(x: i32, y: i32) {
    std::thread::spawn(move || {
        use windows::core::w;
        use windows::Win32::Foundation::{COLORREF, HINSTANCE, LPARAM, LRESULT, WPARAM};
        use windows::Win32::Graphics::Gdi::{
            BeginPaint, CreatePen, CreateSolidBrush, DeleteObject, Ellipse, EndPaint, FillRect,
            GetStockObject, SelectObject, HOLLOW_BRUSH, PAINTSTRUCT, PS_SOLID,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW,
            RegisterClassW, SetLayeredWindowAttributes, ShowWindow, TranslateMessage,
            LWA_COLORKEY, MSG, PM_REMOVE, SW_SHOWNOACTIVATE, WM_PAINT, WNDCLASSW,
            WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
            WS_POPUP,
        };

        const SIZE: i32 = 44;
        const KEY: u32 = 0x00FF_00FF; // magenta chroma-key

        unsafe extern "system" fn wnd_proc(
            hwnd: windows::Win32::Foundation::HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            if msg == WM_PAINT {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let bg = CreateSolidBrush(COLORREF(KEY));
                FillRect(hdc, &ps.rcPaint, bg);
                let _ = DeleteObject(bg.into());
                let pen = CreatePen(PS_SOLID, 4, COLORREF(0x0026_26DC)); // crisp red ring (BGR)
                let old_pen = SelectObject(hdc, pen.into());
                let old_brush = SelectObject(hdc, GetStockObject(HOLLOW_BRUSH));
                let _ = Ellipse(hdc, 4, 4, SIZE - 4, SIZE - 4);
                SelectObject(hdc, old_brush);
                SelectObject(hdc, old_pen);
                let _ = DeleteObject(pen.into());
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }

        unsafe {
            let class_name = w!("CoucouClickRipple");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let Ok(hwnd) = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
                class_name,
                w!(""),
                WS_POPUP,
                x - SIZE / 2,
                y - SIZE / 2,
                SIZE,
                SIZE,
                None,
                None,
                Some(HINSTANCE::default()),
                None,
            ) else {
                return;
            };
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(KEY), 255, LWA_COLORKEY);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let start = std::time::Instant::now();
            let mut msg = MSG::default();
            while start.elapsed() < std::time::Duration::from_millis(450) {
                while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            let _ = DestroyWindow(hwnd);
        }
    });
}

pub fn scroll_at(delta: i32) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_WHEEL, MOUSEINPUT,
        };
        let input = [INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: delta as u32,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }];
        super::guard::note_agent_input_now();
        let sent = unsafe { SendInput(&input, std::mem::size_of::<INPUT>() as i32) };
        if sent == 0 {
            return Err("SendInput scroll rejected.".into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = delta;
        Err("Desktop scroll requires Windows.".into())
    }
}

pub fn type_text(text: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
            VIRTUAL_KEY, VK_RETURN,
        };
        let mut inputs = Vec::new();
        for unit in text.encode_utf16().take(500) {
            if unit == b'\r' as u16 {
                continue;
            }
            if unit == b'\n' as u16 {
                inputs.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_RETURN,
                            wScan: 0,
                            dwFlags: Default::default(),
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                });
                inputs.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_RETURN,
                            wScan: 0,
                            dwFlags: KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                });
                continue;
            }
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }
        if inputs.is_empty() {
            return Ok(());
        }
        super::guard::note_agent_input_now();
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent == 0 {
            return Err("SendInput typing rejected.".into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        Err("Desktop typing requires Windows.".into())
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ParsedKey {
    vk: u16,
    extended: bool,
    modifier: bool,
}

#[cfg(any(windows, test))]
fn expand_hotkey_tokens(keys: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in keys {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.len() > 1 && trimmed.contains('+') {
            for part in trimmed.split('+') {
                let p = part.trim();
                if !p.is_empty() {
                    out.push(p.to_string());
                }
            }
        } else {
            out.push(trimmed.to_string());
        }
    }
    out
}

#[cfg(any(windows, test))]
fn parse_key_token(raw: &str) -> Result<ParsedKey, String> {
    let key = raw.trim().to_ascii_lowercase();
    let parsed = match key.as_str() {
        "ctrl" | "control" | "lctrl" | "rctrl" => ParsedKey { vk: 0x11, extended: false, modifier: true },
        "alt" | "option" | "lalt" | "ralt" => ParsedKey { vk: 0x12, extended: false, modifier: true },
        "shift" | "lshift" | "rshift" => ParsedKey { vk: 0x10, extended: false, modifier: true },
        "win" | "windows" | "lwin" | "meta" | "super" | "cmd" | "command" => {
            ParsedKey { vk: 0x5B, extended: true, modifier: true }
        }
        "rwin" => ParsedKey { vk: 0x5C, extended: true, modifier: true },
        "enter" | "return" => ParsedKey { vk: 0x0D, extended: false, modifier: false },
        "tab" => ParsedKey { vk: 0x09, extended: false, modifier: false },
        "esc" | "escape" => ParsedKey { vk: 0x1B, extended: false, modifier: false },
        "space" => ParsedKey { vk: 0x20, extended: false, modifier: false },
        "backspace" | "back" => ParsedKey { vk: 0x08, extended: false, modifier: false },
        "del" | "delete" => ParsedKey { vk: 0x2E, extended: true, modifier: false },
        "ins" | "insert" => ParsedKey { vk: 0x2D, extended: true, modifier: false },
        "home" => ParsedKey { vk: 0x24, extended: true, modifier: false },
        "end" => ParsedKey { vk: 0x23, extended: true, modifier: false },
        "pageup" | "pgup" => ParsedKey { vk: 0x21, extended: true, modifier: false },
        "pagedown" | "pgdn" => ParsedKey { vk: 0x22, extended: true, modifier: false },
        "up" | "arrowup" => ParsedKey { vk: 0x26, extended: true, modifier: false },
        "down" | "arrowdown" => ParsedKey { vk: 0x28, extended: true, modifier: false },
        "left" | "arrowleft" => ParsedKey { vk: 0x25, extended: true, modifier: false },
        "right" | "arrowright" => ParsedKey { vk: 0x27, extended: true, modifier: false },
        s if s.starts_with('f') && s.len() <= 3 => {
            let n = s[1..].parse::<u16>().map_err(|_| format!("Unknown key in hotkey: {raw}"))?;
            if !(1..=24).contains(&n) {
                return Err(format!("Unknown key in hotkey: {raw}"));
            }
            ParsedKey { vk: 0x70 + (n - 1), extended: false, modifier: false }
        }
        s if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() => {
            ParsedKey { vk: s.as_bytes()[0].to_ascii_uppercase() as u16, extended: false, modifier: false }
        }
        _ => return Err(format!("Unknown key in hotkey: {raw}")),
    };
    Ok(parsed)
}

#[cfg(any(windows, test))]
fn parse_hotkey(keys: &[String]) -> Result<Vec<ParsedKey>, String> {
    let expanded = expand_hotkey_tokens(keys);
    if expanded.is_empty() {
        return Err("No valid keys in hotkey".into());
    }
    let mut parsed = Vec::with_capacity(expanded.len());
    for tok in &expanded {
        parsed.push(parse_key_token(tok)?);
    }
    Ok(parsed)
}

pub fn send_hotkey(keys: &[String]) -> Result<(), String> {
    let parsed = parse_hotkey(keys)?;
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            GetKeyboardLayout, MapVirtualKeyExW, MapVirtualKeyW, SendInput, INPUT, INPUT_0,
            INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
            MAPVK_VK_TO_VSC_EX, VIRTUAL_KEY,
        };
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

        let layout = unsafe {
            let fg = GetForegroundWindow();
            let tid = if !fg.0.is_null() { GetWindowThreadProcessId(fg, None) } else { 0 };
            GetKeyboardLayout(tid)
        };
        let resolve_scan = |vk: u16| -> u16 {
            let raw = unsafe {
                if !layout.0.is_null() {
                    MapVirtualKeyExW(vk as u32, MAPVK_VK_TO_VSC_EX, Some(layout))
                } else {
                    MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC_EX)
                }
            };
            (raw & 0xff) as u16
        };
        let send_stroke = |k: ParsedKey, pressed: bool| -> Result<(), String> {
            super::guard::note_agent_input_now();
            let mut flags = if pressed { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP };
            if k.extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            let input = [INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(k.vk),
                        wScan: resolve_scan(k.vk),
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            }];
            let sent = unsafe { SendInput(&input, std::mem::size_of::<INPUT>() as i32) };
            if sent == 0 {
                return Err("SendInput hotkey rejected.".into());
            }
            Ok(())
        };

        // Press modifiers first, hold briefly so Windows shell hooks (Win+M / Win+D) register,
        // then press main keys, release main keys, and release modifiers in reverse order.
        let (mods, main): (Vec<ParsedKey>, Vec<ParsedKey>) =
            parsed.into_iter().partition(|k| k.modifier);
        let mut held: Vec<ParsedKey> = Vec::new();
        for &m in &mods {
            if let Err(err) = send_stroke(m, true) {
                for &h in held.iter().rev() {
                    let _ = send_stroke(h, false);
                }
                return Err(err);
            }
            held.push(m);
        }
        if !mods.is_empty() && !main.is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        for &k in &main {
            if let Err(err) = send_stroke(k, true) {
                for &h in held.iter().rev() {
                    let _ = send_stroke(h, false);
                }
                return Err(err);
            }
            held.push(k);
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
        let mut first_err: Option<String> = None;
        for &h in held.iter().rev() {
            if let Err(err) = send_stroke(h, false) {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
            if h.modifier && !main.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = parsed;
        Err("Desktop hotkeys require Windows.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_parser_supports_windows_aliases_and_rejects_unknown_keys() {
        let win_m = parse_hotkey(&["windows".into(), "m".into()]).unwrap();
        assert_eq!(win_m.len(), 2);
        assert!(win_m[0].modifier && win_m[0].extended && win_m[0].vk == 0x5B);
        assert!(!win_m[1].modifier && win_m[1].vk == b'M' as u16);

        let combo = parse_hotkey(&["Win+D".into()]).unwrap();
        assert_eq!(combo.len(), 2);
        assert_eq!(combo[0].vk, 0x5B);
        assert_eq!(combo[1].vk, b'D' as u16);

        let lwin = parse_hotkey(&["lwin".into(), "r".into()]).unwrap();
        assert_eq!(lwin[0].vk, 0x5B);

        // Must fail loudly instead of silently dropping an unknown modifier.
        let err = parse_hotkey(&["boguskey".into(), "m".into()]).unwrap_err();
        assert!(err.contains("boguskey"), "{err}");
    }
}

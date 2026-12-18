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
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1);
        let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(1);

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

pub fn send_hotkey(keys: &[String]) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
            KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE,
            VK_DOWN, VK_ESCAPE, VK_F1, VK_F10, VK_F11, VK_F12, VK_F2, VK_F3, VK_F4, VK_F5, VK_F6,
            VK_F7, VK_F8, VK_F9, VK_LEFT, VK_LWIN, VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT,
            VK_SPACE, VK_TAB, VK_UP,
        };
        let vks: Vec<(VIRTUAL_KEY, bool)> = keys
            .iter()
            .filter_map(|k| match k.trim().to_lowercase().as_str() {
                "ctrl" | "control" => Some((VK_CONTROL, false)),
                "alt" => Some((VK_MENU, false)),
                "shift" => Some((VK_SHIFT, false)),
                "win" | "meta" | "super" => Some((VK_LWIN, true)),
                "enter" | "return" => Some((VK_RETURN, false)),
                "tab" => Some((VK_TAB, false)),
                "esc" | "escape" => Some((VK_ESCAPE, false)),
                "space" => Some((VK_SPACE, false)),
                "backspace" | "back" => Some((VK_BACK, false)),
                "del" | "delete" => Some((VK_DELETE, true)),
                "up" => Some((VK_UP, true)),
                "down" => Some((VK_DOWN, true)),
                "left" => Some((VK_LEFT, true)),
                "right" => Some((VK_RIGHT, true)),
                "f1" => Some((VK_F1, false)),
                "f2" => Some((VK_F2, false)),
                "f3" => Some((VK_F3, false)),
                "f4" => Some((VK_F4, false)),
                "f5" => Some((VK_F5, false)),
                "f6" => Some((VK_F6, false)),
                "f7" => Some((VK_F7, false)),
                "f8" => Some((VK_F8, false)),
                "f9" => Some((VK_F9, false)),
                "f10" => Some((VK_F10, false)),
                "f11" => Some((VK_F11, false)),
                "f12" => Some((VK_F12, false)),
                s if s.len() == 1 => {
                    let b = s.as_bytes()[0].to_ascii_uppercase();
                    if b.is_ascii_alphanumeric() { Some((VIRTUAL_KEY(b as u16), false)) } else { None }
                }
                _ => None,
            })
            .collect();
        if vks.is_empty() {
            return Err("No valid keys in hotkey".into());
        }
        let key_evt = |vk, extended: bool, extra: KEYBD_EVENT_FLAGS| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if extended { extra | KEYEVENTF_EXTENDEDKEY } else { extra },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let mut down_seq = Vec::with_capacity(vks.len());
        for &(vk, ext) in &vks {
            down_seq.push(key_evt(vk, ext, KEYBD_EVENT_FLAGS(0)));
        }
        let mut up_seq = Vec::with_capacity(vks.len());
        for &(vk, ext) in vks.iter().rev() {
            up_seq.push(key_evt(vk, ext, KEYEVENTF_KEYUP));
        }
        let sent_down = unsafe { SendInput(&down_seq, std::mem::size_of::<INPUT>() as i32) };
        std::thread::sleep(std::time::Duration::from_millis(15));
        let sent_up = unsafe { SendInput(&up_seq, std::mem::size_of::<INPUT>() as i32) };
        if sent_down == 0 || sent_up == 0 {
            return Err("SendInput hotkey rejected.".into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = keys;
        Err("Desktop hotkeys require Windows.".into())
    }
}

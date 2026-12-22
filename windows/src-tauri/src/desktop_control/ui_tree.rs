//! Structured Windows UI Automation (`IUIAutomation`) tree reader.
//! Returns interactive control names, types, and screen center coordinates so
//! multimodal models can click reliably without guessing coordinates blindly.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiNode {
    pub name: String,
    pub control_type: String,
    pub automation_id: String,
    pub center_x: i32,
    pub center_y: i32,
    pub enabled: bool,
    pub is_password: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiSnapshot {
    pub window_title: String,
    pub elevated: bool,
    pub nodes: Vec<UiNode>,
}

pub fn read_foreground_tree() -> UiSnapshot {
    #[cfg(windows)]
    {
        win_impl::snapshot()
    }
    #[cfg(not(windows))]
    {
        UiSnapshot {
            window_title: String::new(),
            elevated: false,
            nodes: Vec::new(),
        }
    }
}

#[cfg(windows)]
mod win_impl {
    use super::{UiNode, UiSnapshot};
    use std::collections::VecDeque;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, TreeScope_Subtree,
        UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId,
        UIA_EditControlTypeId, UIA_HyperlinkControlTypeId, UIA_ListItemControlTypeId,
        UIA_MenuItemControlTypeId, UIA_RadioButtonControlTypeId, UIA_TabItemControlTypeId,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW};

    const MAX_NODES: usize = 120;

    fn control_label(id: i32) -> Option<&'static str> {
        if id == UIA_ButtonControlTypeId.0 {
            Some("Button")
        } else if id == UIA_EditControlTypeId.0 {
            Some("Edit")
        } else if id == UIA_MenuItemControlTypeId.0 {
            Some("MenuItem")
        } else if id == UIA_TabItemControlTypeId.0 {
            Some("TabItem")
        } else if id == UIA_CheckBoxControlTypeId.0 {
            Some("CheckBox")
        } else if id == UIA_RadioButtonControlTypeId.0 {
            Some("RadioButton")
        } else if id == UIA_ComboBoxControlTypeId.0 {
            Some("ComboBox")
        } else if id == UIA_HyperlinkControlTypeId.0 {
            Some("Link")
        } else if id == UIA_ListItemControlTypeId.0 {
            Some("ListItem")
        } else {
            None
        }
    }

    pub fn snapshot() -> UiSnapshot {
        let hwnd = unsafe { GetForegroundWindow() };
        let elevated = crate::desktop_control::guard::is_foreground_elevated();
        let mut title_buf = [0u16; 256];
        let len = unsafe { GetWindowTextW(hwnd, &mut title_buf) }.max(0) as usize;
        let window_title = String::from_utf16_lossy(&title_buf[..len]);
        let mut nodes = Vec::new();
        if hwnd.0.is_null() {
            return UiSnapshot { window_title, elevated, nodes };
        }

        let com_ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        struct ComDrop(bool);
        impl Drop for ComDrop {
            fn drop(&mut self) {
                if self.0 {
                    unsafe { CoUninitialize() };
                }
            }
        }
        let _com = ComDrop(com_ok);

        let Ok(uia) = (unsafe { CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }) else {
            return UiSnapshot { window_title, elevated, nodes };
        };
        let Ok(root) = (unsafe { uia.ElementFromHandle(hwnd) }) else {
            return UiSnapshot { window_title, elevated, nodes };
        };
        let Ok(walker) = (unsafe { uia.ControlViewWalker() }) else {
            return UiSnapshot { window_title, elevated, nodes };
        };

        // BFS traversal capped for sub-50 ms responsiveness.
        let mut queue: VecDeque<IUIAutomationElement> = VecDeque::new();
        let mut visited = 0usize;
        if let Ok(first) = unsafe { walker.GetFirstChildElement(&root) } {
            queue.push_back(first);
        }
        while let Some(el) = queue.pop_front() {
            visited += 1;
            if visited > 1200 || nodes.len() >= MAX_NODES {
                break;
            }
            if let Ok(next_sib) = unsafe { walker.GetNextSiblingElement(&el) } {
                queue.push_back(next_sib);
            }
            if let Ok(child) = unsafe { walker.GetFirstChildElement(&el) } {
                queue.push_back(child);
            }
            let ctype = unsafe { el.CurrentControlType() }.map(|t| t.0).unwrap_or(0);
            let Some(kind) = control_label(ctype) else { continue };
            let offscreen = unsafe { el.CurrentIsOffscreen() }.map(|b| b.as_bool()).unwrap_or(true);
            if offscreen {
                continue;
            }
            let Ok(rect) = (unsafe { el.CurrentBoundingRectangle() }) else { continue };
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if w <= 2 || h <= 2 {
                continue;
            }
            let name = unsafe { el.CurrentName() }.map(|b| b.to_string()).unwrap_or_default();
            let auto_id = unsafe { el.CurrentAutomationId() }.map(|b| b.to_string()).unwrap_or_default();
            if name.trim().is_empty() && auto_id.trim().is_empty() {
                continue;
            }
            let enabled = unsafe { el.CurrentIsEnabled() }.map(|b| b.as_bool()).unwrap_or(true);
            let is_password = unsafe { el.CurrentIsPassword() }.map(|b| b.as_bool()).unwrap_or(false);
            nodes.push(UiNode {
                name: name.trim().chars().take(80).collect(),
                control_type: kind.into(),
                automation_id: auto_id.trim().chars().take(64).collect(),
                center_x: rect.left + w / 2,
                center_y: rect.top + h / 2,
                enabled,
                is_password,
            });
        }
        let _ = TreeScope_Subtree;
        UiSnapshot { window_title, elevated, nodes }
    }
}

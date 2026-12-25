//! Structured Windows UI Automation (`IUIAutomation`) tree reader.
//! Returns interactive control names, types, and screen center coordinates so
//! multimodal models can click reliably without guessing coordinates blindly.

use std::sync::{LazyLock, Mutex};

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiNode {
    pub id: String,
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
    #[serde(skip)]
    pub window_hwnd: isize,
}

static LAST_SNAPSHOT: LazyLock<Mutex<Option<UiSnapshot>>> = LazyLock::new(|| Mutex::new(None));

impl UiSnapshot {
    /// Compact text listing (`e1 [Button] "New tab"`) for low-token model inspection.
    pub fn compact_elements(&self, max_items: usize) -> String {
        let mut lines = Vec::new();
        for node in self.nodes.iter().take(max_items) {
            let label = if node.name.trim().is_empty() {
                node.automation_id.as_str()
            } else {
                node.name.as_str()
            };
            let disabled = if node.enabled { "" } else { " (disabled)" };
            lines.push(format!("{} [{}] \"{}\"{}", node.id, node.control_type, label, disabled));
        }
        lines.join("\n")
    }
}

/// Resolves an element ID (`"e1"`, `"e2"`, …) from the most recent `inspect` snapshot.
/// Fails cleanly if the foreground window changed since `inspect` was called.
pub fn resolve_element_id(raw_id: &str) -> Result<UiNode, String> {
    let id = raw_id.trim();
    if id.is_empty() {
        return Err("failed: Empty element id. Call inspect first.".into());
    }
    let guard = LAST_SNAPSHOT.lock().unwrap();
    let Some(snap) = guard.as_ref() else {
        return Err("failed: No inspect snapshot available yet. Call inspect first.".into());
    };
    let cur_hwnd = super::guard::capture_foreground_hwnd();
    if snap.window_hwnd != 0 && cur_hwnd != 0 && snap.window_hwnd != cur_hwnd {
        return Err(
            "failed: Foreground window changed since last inspect — call inspect again before clicking by id."
                .into(),
        );
    }
    snap.nodes
        .iter()
        .find(|n| n.id.eq_ignore_ascii_case(id))
        .cloned()
        .ok_or_else(|| format!("failed: Unknown element id \"{id}\" — call inspect to see current element IDs."))
}

#[cfg(test)]
pub fn store_snapshot_for_test(snap: UiSnapshot) {
    *LAST_SNAPSHOT.lock().unwrap() = Some(snap);
}

pub fn read_foreground_tree() -> UiSnapshot {
    let snap = {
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
                window_hwnd: 0,
            }
        }
    };
    *LAST_SNAPSHOT.lock().unwrap() = Some(snap.clone());
    snap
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
        let window_hwnd = hwnd.0 as isize;
        let mut nodes = Vec::new();
        if hwnd.0.is_null() {
            return UiSnapshot { window_title, elevated, nodes, window_hwnd };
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
            return UiSnapshot { window_title, elevated, nodes, window_hwnd };
        };
        let Ok(root) = (unsafe { uia.ElementFromHandle(hwnd) }) else {
            return UiSnapshot { window_title, elevated, nodes, window_hwnd };
        };
        let Ok(walker) = (unsafe { uia.ControlViewWalker() }) else {
            return UiSnapshot { window_title, elevated, nodes, window_hwnd };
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
            let next_id = format!("e{}", nodes.len() + 1);
            nodes.push(UiNode {
                id: next_id,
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
        UiSnapshot { window_title, elevated, nodes, window_hwnd }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_id_snapshot_formats_and_resolves_case_insensitively() {
        store_snapshot_for_test(UiSnapshot {
            window_title: "Edge".into(),
            elevated: false,
            window_hwnd: 0,
            nodes: vec![
                UiNode {
                    id: "e1".into(),
                    name: "New tab".into(),
                    control_type: "Button".into(),
                    automation_id: "newtab".into(),
                    center_x: 120,
                    center_y: 20,
                    enabled: true,
                    is_password: false,
                },
                UiNode {
                    id: "e2".into(),
                    name: "Delete".into(),
                    control_type: "Button".into(),
                    automation_id: "".into(),
                    center_x: 300,
                    center_y: 400,
                    enabled: false,
                    is_password: false,
                },
            ],
        });
        let found = resolve_element_id("E1").unwrap();
        assert_eq!(found.name, "New tab");
        assert_eq!((found.center_x, found.center_y), (120, 20));
        assert!(resolve_element_id("e99").unwrap_err().contains("Unknown element id"));
        let compact = LAST_SNAPSHOT.lock().unwrap().as_ref().unwrap().compact_elements(10);
        assert!(compact.contains("e1 [Button] \"New tab\""), "{compact}");
        assert!(compact.contains("e2 [Button] \"Delete\" (disabled)"), "{compact}");
    }
}

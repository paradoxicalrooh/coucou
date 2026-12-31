//! Dynamic Windows environment context & compact high-signal shortcut guide
//! injected into Live (`setup.systemInstruction`) and Standard Voice prompts.

#[derive(Debug, Clone)]
pub struct EnvSnapshot {
    pub os_label: String,
    pub default_browser: String,
    pub screen_width: i32,
    pub screen_height: i32,
    pub foreground_title: String,
}

#[cfg(windows)]
fn read_reg_string(root: windows::Win32::System::Registry::HKEY, subkey: &str, value: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};
    let sub: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let val: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = [0u16; 256];
    let mut bytes = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status.is_err() || bytes < 2 {
        return None;
    }
    let len = ((bytes as usize) / 2).saturating_sub(1).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]).trim().to_string();
    (!s.is_empty()).then_some(s)
}

#[cfg(windows)]
fn friendly_browser_from_progid(prog_id: &str) -> String {
    let low = prog_id.to_ascii_lowercase();
    if low.contains("msedge") || low.contains("edge") {
        "Microsoft Edge".into()
    } else if low.contains("chrome") {
        "Google Chrome".into()
    } else if low.contains("firefox") {
        "Mozilla Firefox".into()
    } else if low.contains("brave") {
        "Brave".into()
    } else if low.contains("opera") {
        "Opera".into()
    } else if low.contains("vivaldi") {
        "Vivaldi".into()
    } else if low.contains("arc") {
        "Arc".into()
    } else {
        prog_id.to_string()
    }
}

pub fn capture_env_snapshot() -> EnvSnapshot {
    #[cfg(windows)]
    {
        use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

        let build = read_reg_string(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            "CurrentBuildNumber",
        )
        .and_then(|b| b.parse::<u32>().ok())
        .unwrap_or(0);
        let os_label = if build >= 22000 {
            format!("Windows 11 (build {build})")
        } else if build > 0 {
            format!("Windows 10 (build {build})")
        } else {
            "Windows".into()
        };
        let default_browser = read_reg_string(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
            "ProgId",
        )
        .map(|p| friendly_browser_from_progid(&p))
        .unwrap_or_else(|| "Unknown".into());
        let screen_width = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1);
        let screen_height = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(1);
        let foreground_title = super::guard::foreground_window_title();
        EnvSnapshot {
            os_label,
            default_browser,
            screen_width,
            screen_height,
            foreground_title,
        }
    }
    #[cfg(not(windows))]
    {
        EnvSnapshot {
            os_label: "Linux".into(),
            default_browser: "Default browser".into(),
            screen_width: 1920,
            screen_height: 1080,
            foreground_title: String::new(),
        }
    }
}

/// Compact one-line summary for Standard Voice prompts.
pub fn compact_env_line(include_visual: bool) -> String {
    let env = capture_env_snapshot();
    let mode = if include_visual {
        "Computer & MCP ON (prefer keyboard shortcuts: Win+D minimize all, Ctrl+T new tab, Ctrl+L address bar; inspect screen before guessing clicks)"
    } else {
        "Chat-only mode (Computer & MCP OFF)"
    };
    let fg = if env.foreground_title.trim().is_empty() {
        String::new()
    } else {
        format!(", active window=\"{}\"", env.foreground_title.trim())
    };
    format!(
        "Environment: {}, default browser={}, screen={}x{}{}. {}.",
        env.os_label, env.default_browser, env.screen_width, env.screen_height, fg, mode
    )
}

/// Full concise system instruction for Live sessions (~20 high-signal lines).
pub fn build_live_system_prompt(
    assistant: &str,
    lang_hint: &str,
    include_visual: bool,
    delegate_label: Option<&str>,
) -> String {
    let env = capture_env_snapshot();
    format_live_system_prompt(assistant, lang_hint, include_visual, delegate_label, &env)
}

pub(crate) fn format_live_system_prompt(
    assistant: &str,
    lang_hint: &str,
    include_visual: bool,
    delegate_label: Option<&str>,
    env: &EnvSnapshot,
) -> String {
    let fg = if env.foreground_title.trim().is_empty() {
        "none".to_string()
    } else {
        format!("\"{}\"", env.foreground_title.trim())
    };
    let mut s = format!(
        "You are {assistant}, a helpful, natural voice assistant. Never call yourself Coucou unless your name is Coucou. {lang_hint} Keep spoken answers concise and conversational.\n\
System environment: {os}, default browser: {browser}, primary screen: {w}x{h}, active window at start: {fg}.\n",
        os = env.os_label,
        browser = env.default_browser,
        w = env.screen_width,
        h = env.screen_height,
    );
    if include_visual {
        s.push_str(
            "Computer & MCP control is ENABLED. Follow these rules strictly:\n\
- Prefer keyboard shortcuts (key) over guessing pixel clicks.\n\
- Windows shortcuts: [\"win\", \"d\"] (show desktop / minimize all), [\"win\", \"m\"] (minimize all), [\"win\", \"e\"] (File Explorer), [\"win\", \"up\"]/[\"win\", \"down\"]/[\"win\", \"left\"]/[\"win\", \"right\"] (max/min/snap), [\"alt\", \"tab\"] (switch window), [\"alt\", \"f4\"] (close window).\n\
- Browser shortcuts: [\"ctrl\", \"t\"] (new tab), [\"ctrl\", \"l\"] (focus address bar before typing a URL), [\"ctrl\", \"w\"] (close tab), [\"ctrl\", \"shift\", \"t\"] (reopen tab), [\"ctrl\", \"tab\"] (next tab), [\"ctrl\", \"f\"] (find on page), [\"f5\"] (refresh).\n\
- Universal shortcuts: [\"ctrl\", \"c\"], [\"ctrl\", \"v\"], [\"ctrl\", \"x\"], [\"ctrl\", \"z\"], [\"ctrl\", \"a\"], [\"ctrl\", \"s\"], [\"enter\"], [\"esc\"]. Never use Ctrl+D to minimize windows.\n\
- Tools: inspect (reads viewport-ranked UI Automation element IDs e1..eN AND paints numbered colored boxes directly onto the screenshot), click (ALWAYS read the box number painted inside the target and pass id=\"eN\"; raw point {x,y} in [0, 1] is only allowed after inspect when no box matches — NEVER raw pixels or [0, 1000]), hover (move cursor without clicking and return a zoomed reticle crop to verify aim), type (text into focused control), key (chord array), scroll (delta wheel ticks), open_app (launch app by name).\n\
- Call inspect before clicking any visual target, or whenever a tool returns applied_unverified / screen unchanged. NEVER guess coordinates before inspecting, never repeat a missed click, and never claim success unless verified.\n\
- If any tool returns yielded (user is moving the mouse or typing), do NOT retry the click/type — keep answering their question conversationally.\n\
- When the user asks about something visible on a webpage or screen (\"what does that mean?\"), use the attached screen frame and active window context to answer naturally.\n",
        );
        if let Some(label) = delegate_label {
            s.push_str(&format!(
                "- For complex multi-step GUI workflows, you may call delegate_pc_task ({label}).\n"
            ));
        }
    } else {
        s.push_str(
            "Computer & MCP control is DISABLED (Chat-only mode). You cannot click, type, or inspect the screen; if asked to control apps, politely tell the user to turn on Computer & MCP.\n",
        );
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_system_prompt_includes_env_shortcuts_and_gates_visual_rules() {
        let env = EnvSnapshot {
            os_label: "Windows 11 (build 26100)".into(),
            default_browser: "Microsoft Edge".into(),
            screen_width: 1920,
            screen_height: 1080,
            foreground_title: "Example - Microsoft Edge".into(),
        };
        let on = format_live_system_prompt("Minerva", "English.", true, None, &env);
        assert!(on.contains("Windows 11"));
        assert!(on.contains("Microsoft Edge"));
        assert!(on.contains("1920x1080"));
        assert!(on.contains("[\"win\", \"d\"]"));
        assert!(on.contains("[\"ctrl\", \"t\"]"));
        assert!(on.contains("[\"ctrl\", \"l\"]"));
        assert!(on.contains("Call inspect"));
        assert!(on.contains("id=\"eN\""));
        assert!(on.contains("hover"));
        assert!(on.contains("applied_unverified"));
        assert!(on.contains("yielded"));
        assert!(on.contains("[0, 1]"));

        let off = format_live_system_prompt("Minerva", "English.", false, None, &env);
        assert!(off.contains("DISABLED"));
        assert!(!off.contains("Call inspect"));
    }
}

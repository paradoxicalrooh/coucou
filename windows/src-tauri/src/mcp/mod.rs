//! Headless stdio Model Context Protocol (MCP) server for Coucou (`coucou.exe --mcp`
//! or `coucou.exe mcp --print-config`), allowing Claude Code, Codex, Cursor, and
//! VS Code agents to inspect Windows UI Automation trees, captures, system stats,
//! and perform guarded desktop actions.

use std::io::{self, BufRead, Write};

use serde_json::{json, Value};

pub fn print_config_json() -> String {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| "coucou.exe".into());
    serde_json::to_string_pretty(&json!({
        "mcpServers": {
            "coucou": {
                "command": exe,
                "args": ["--mcp"]
            }
        }
    }))
    .unwrap_or_default()
}

#[tauri::command]
pub fn mcp_config_json() -> String {
    print_config_json()
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "coucou_ui_tree",
            "description": "Read the active Windows foreground window title, elevation state, and interactive UI Automation controls with coordinates.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "coucou_screenshot",
            "description": "Capture the desktop screen in memory (PNG base64). Requires Computer Control to be enabled in Coucou Settings.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "coucou_system_stats",
            "description": "Read current CPU usage, RAM usage, battery, uptime, and user idle seconds.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "coucou_desktop_action",
            "description": "Execute a guarded mouse/keyboard action (requires Computer Control enabled in Coucou Settings; respects physical takeover and UAC guardrails).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["click", "double_click", "right_click", "type", "hotkey", "scroll", "focus"] },
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "text": { "type": "string" },
                    "keys": { "type": "array", "items": { "type": "string" } },
                    "delta": { "type": "integer" }
                },
                "required": ["kind"]
            }
        }
    ])
}

fn handle_tool_call(name: &str, args: &Value) -> Value {
    let settings = crate::settings::load();
    match name {
        "coucou_ui_tree" => {
            let snap = crate::desktop_control::ui_tree::read_foreground_tree();
            json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&snap).unwrap_or_default() }] })
        }
        "coucou_system_stats" => {
            let stats = crate::system::stats::get_system_stats();
            json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&stats).unwrap_or_default() }] })
        }
        "coucou_screenshot" => {
            if !settings.desktop_control.enabled {
                return json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": "Computer Control is disabled in Coucou Settings → Computer Control." }]
                });
            }
            match crate::capture::screenshot::capture_screen_png_bytes() {
                Some((_, _, png)) => json!({
                    "content": [{ "type": "image", "data": crate::claude::base64_for(&png), "mimeType": "image/png" }]
                }),
                None => json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": "Screen capture failed." }]
                }),
            }
        }
        "coucou_desktop_action" => {
            if !settings.desktop_control.enabled {
                return json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": "Computer Control is disabled in Coucou Settings → Computer Control." }]
                });
            }
            if let Some(why) = crate::desktop_control::guard::check_physical_takeover() {
                return json!({ "isError": true, "content": [{ "type": "text", "text": why }] });
            }
            if crate::desktop_control::guard::is_foreground_elevated() {
                return json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": "Foreground window is elevated (Administrator/UAC). Ask user to act manually." }]
                });
            }
            let kind = args["kind"].as_str().unwrap_or("");
            let keys: Vec<String> = args["keys"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let fg_title = crate::desktop_control::guard::foreground_window_title();
            let risk = crate::desktop_control::guard::classify_action_in_context(
                &settings.desktop_control.mode,
                kind,
                &keys,
                &fg_title,
            );
            if risk == crate::desktop_control::guard::ActionRisk::NeedsConfirm {
                return json!({
                    "isError": true,
                    "content": [{ "type": "text", "text": "Blocked by Confirmation Gate for unattended MCP call. Switch to Auto mode (for non-sensitive targets) or execute manually." }]
                });
            }
            let res = match kind {
                "click" | "double_click" | "right_click" => crate::desktop_control::input::click_at(
                    args["x"].as_i64().unwrap_or(0) as i32,
                    args["y"].as_i64().unwrap_or(0) as i32,
                    kind,
                ),
                "type" => crate::desktop_control::input::type_text(args["text"].as_str().unwrap_or("")),
                "hotkey" => crate::desktop_control::input::send_hotkey(&keys),
                "scroll" => crate::desktop_control::input::scroll_at(args["delta"].as_i64().unwrap_or(-120) as i32),
                "focus" => Ok(()),
                _ => Err(format!("Unknown action {kind}")),
            };
            match res {
                Ok(()) => json!({ "content": [{ "type": "text", "text": format!("Executed {kind}") }] }),
                Err(e) => json!({ "isError": true, "content": [{ "type": "text", "text": e }] }),
            }
        }
        _ => json!({
            "isError": true,
            "content": [{ "type": "text", "text": format!("Unknown tool: {name}") }]
        }),
    }
}

pub fn handle_request(line: &str) -> Option<String> {
    let req: Value = serde_json::from_str(line).ok()?;
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let resp = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "coucou", "version": env!("CARGO_PKG_VERSION") }
            }
        }),
        "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": tool_definitions() }
        }),
        "tools/call" => {
            let name = req.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
            let args = req.pointer("/params/arguments").cloned().unwrap_or_else(|| json!({}));
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": handle_tool_call(name, &args)
            })
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("Method not found: {method}") }
        }),
    };
    Some(resp.to_string())
}

pub fn run_stdio() {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(reply) = handle_request(trimmed) {
            let _ = writeln!(stdout, "{reply}");
            let _ = stdout.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_initialize_and_tools_list_follow_jsonrpc() {
        let init = handle_request(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#).unwrap();
        let v: Value = serde_json::from_str(&init).unwrap();
        assert_eq!(v["id"], 1);
        assert_eq!(v["result"]["serverInfo"]["name"], "coucou");

        let list = handle_request(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).unwrap();
        let lv: Value = serde_json::from_str(&list).unwrap();
        let names: Vec<_> = lv["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names.contains(&"coucou_ui_tree"));
        assert!(names.contains(&"coucou_desktop_action"));
    }
}

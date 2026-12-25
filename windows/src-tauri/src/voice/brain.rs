// « OK Coucou »'s brain: Claude with the user's key and Coucou's tools —
// pills, music, the user's own data, opening an app, preparing an email (the
// mail app opens with it filled in; the user sends it) and Anthropic's web
// search. The conversation lives in memory only and is forgotten 90 s after
// the last turn. Port of ClaudeVoiceBrain.swift.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

const FAST_MODEL: &str = "claude-haiku-4-5";
const FORGET_AFTER: Duration = Duration::from_secs(90);

pub struct Brain {
    messages: Vec<Value>,
    last: Instant,
}

impl Default for Brain {
    fn default() -> Self {
        Self { messages: Vec::new(), last: Instant::now() }
    }
}

pub struct Reply {
    pub text: String,
    pub acted: bool,
    pub error: Option<String>,
}

fn tools(include_desktop_visual: bool) -> Vec<Value> {
    let mut list = vec![
        json!({
            "name": "pills",
            "description": "Add, remove, set as main or list the pills shown in the island at the top of the screen. At most 4 pills besides the main one: remove one first if needed.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add", "remove", "set_main", "list"] },
                    "names": { "type": "array", "items": { "type": "string" }, "description": "Pill names as listed (e.g. Stripe, GitHub, Cursor). Empty for list." }
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "music",
            "description": "Control Spotify: play or pause, next, previous, set the volume, or search a song, an artist or a playlist in Spotify.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["play_pause", "next", "previous", "set_volume", "search"] },
                    "query": { "type": "string", "description": "What to search, for search." },
                    "volume": { "type": "integer", "description": "0-100 for set_volume." }
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "service_info",
            "description": "Read the user's real data that Coucou already has, as JSON: the active pills, the agent sessions (Claude Code, Codex…) and what they are doing, Claude or Codex plan usage, Spotify now playing, and the services' latest data (Stripe, GitHub, Vercel, Resend, n8n, Notion, Cal.com).",
            "input_schema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "open_app",
            "description": "Open an app on this computer by name (Firefox, VS Code, Notion, Spotify…).",
            "input_schema": { "type": "object", "properties": { "name": { "type": "string" } }, "required": ["name"] }
        }),
        json!({
            "name": "prepare_email",
            "description": "Open the user's mail app with an email filled in, for them to check and send (it is never sent automatically). The recipient must be an email address.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "recipient": { "type": "string", "description": "An email address." },
                    "subject": { "type": "string" },
                    "body": { "type": "string", "description": "The full email text, written for the user." }
                },
                "required": ["recipient", "subject", "body"]
            }
        }),
        json!({
            "name": "pc_status",
            "description": "Read current PC vitals and health alerts: CPU %, RAM %, free disk space, battery %, top 3 RAM-heavy apps, startup app count, and reclaimable temp size.",
            "input_schema": { "type": "object", "properties": {} }
        }),
        json!({ "type": "web_search_20250305", "name": "web_search", "max_uses": 3 }),
    ];
    if include_desktop_visual {
        list.push(json!({
            "name": "desktop_ui_tree",
            "description": "Inspect interactive UI elements (buttons, inputs, tabs, coordinates) of the active desktop window.",
            "input_schema": { "type": "object", "properties": {} }
        }));
        list.push(json!({
            "name": "desktop_screenshot",
            "description": "Capture a screenshot of the screen (excluding Coucou's own HUD) to inspect layout visually.",
            "input_schema": { "type": "object", "properties": {} }
        }));
        list.push(json!({
            "name": "desktop_action",
            "description": "Perform a guarded desktop input action (focus, click x/y, type text, hotkey, scroll). Protected actions require user confirmation.",
            "input_schema": {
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
        }));
    }
    list
}

pub fn assistant_name(app: &AppHandle) -> String {
    let raw = crate::flow::get(app)
        .map(|f| f.store.lock().unwrap().prefs.wake_phrase.clone())
        .unwrap_or_default();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Minerva".into();
    }
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["okay ", "ok ", "hey "] {
        if lower.starts_with(prefix) && trimmed.len() > prefix.len() {
            return trimmed[prefix.len()..].trim().to_string();
        }
    }
    trimmed.to_string()
}

fn system_prompt(name: &str, pills: &str, include_visual: bool) -> String {
    let t = crate::platform::local_time();
    let os = if cfg!(windows) { "Windows" } else { "Linux" };
    let env_line = crate::desktop_control::context::compact_env_line(include_visual);
    format!(
        "You are {name}, a voice assistant living at the top of the screen of the user's {os} computer, a bit like Jarvis: \
quick, warm, a little playful. Never call yourself Coucou unless your name is Coucou. It is {:04}-{:02}-{:02} {:02}:{:02}.\n\
{env_line}\n\
Everything you write is read aloud: answer in the language the user spoke (for Hindi, write natural conversational Hindi in Devanagari script so text-to-speech pronounces it clearly), in one or two short sentences, \
no markdown, no lists, no emojis, no links.\n\
Act with the tools instead of describing: pills, music, service_info for the user's own data, open_app, \
prepare_email, and web_search for anything current (weather, news, scores, prices, facts you are not sure of). \
Never invent the user's data.\n\
Email: gather the recipient's address, the subject and what to say (write the text yourself from what the user \
wants to say, in the language they used), asking for what is missing one short question at a time, then call \
prepare_email. The email is never sent by you: the user checks it in their mail app and sends it.\n\
When you need an answer from the user, end with one short question. Otherwise never end with a question.\n\
Pills: {pills}",
        t.year, t.month, t.day, t.hour, t.minute
    )
}

fn openai_tools(include_desktop_visual: bool) -> Vec<Value> {
    tools(include_desktop_visual)
        .into_iter()
        .filter(|t| t["name"].as_str() != Some("web_search"))
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t["name"],
                    "description": t["description"],
                    "parameters": t["input_schema"],
                }
            })
        })
        .collect()
}

impl Brain {
    pub fn respond(&mut self, app: &AppHandle, transcript: &str) -> Option<Reply> {
        self.respond_with_role(app, transcript, super::router::RouteRole::Voice)
    }

    pub fn respond_with_role(
        &mut self,
        app: &AppHandle,
        transcript: &str,
        role: super::router::RouteRole,
    ) -> Option<Reply> {
        if self.last.elapsed() > FORGET_AFTER {
            self.messages.clear();
        }
        self.last = Instant::now();

        // Tier 0 deterministic fast-path (~0 ms, bypasses heavy reasoning models)
        if let Some(super::router::FastPath::Tool { name, args, spoken_ok }) =
            super::router::try_fast_path(transcript)
        {
            let (result, acted) = super::run_tool(app, name, &args);
            let spoken = if acted {
                spoken_ok.to_string()
            } else {
                result
            };
            return Some(Reply { text: spoken, acted, error: None });
        }

        let settings = app
            .try_state::<crate::Shared>()
            .map(|s| s.settings.lock().unwrap().clone())
            .unwrap_or_default();
        let fast_override = crate::flow::get(app)
            .map(|f| f.store.lock().unwrap().prefs.router_fast_model.clone())
            .unwrap_or_default();
        let route = super::router::resolve_route_for(&settings, role, &fast_override);
        let desktop_enabled = settings.desktop_control.enabled;

        // Enforce Multimodal vs Text-Only Limited Mode gate: never capture screenshots
        // or expose visual control tools if the selected model is text-only.
        if route.limited_text_only && desktop_enabled && super::router::needs_visual_desktop(transcript) {
            return Some(Reply {
                text: crate::i18n::t("Limited text-only mode is active with this model: switch to a multimodal model in Settings → Chat for screen access."),
                acted: false,
                error: None,
            });
        }
        let include_visual = desktop_enabled && route.is_multimodal;

        self.messages.push(json!({ "role": "user", "content": transcript }));
        self.trim();
        let pills = super::ask_island(app, "pills", json!({ "action": "list" })).unwrap_or_default();
        let name = assistant_name(app);
        let system = system_prompt(&name, &pills, include_visual);

        if route.is_local_server {
            return self.respond_local_server(app, &settings, &route.provider_id, &route.model, &system, include_visual);
        }
        if route.provider_id != "anthropic" {
            return self.respond_openai_compat(app, &route.provider_id, &route.model, &system, include_visual);
        }
        let tools = tools(include_visual);
        let mut acted = false;
        let mut spoken = String::new();
        for _ in 0..8 {
            let turn = tauri::async_runtime::block_on(async {
                match crate::claude::voice_turn(FAST_MODEL, &system, &self.messages, &tools).await {
                    Ok(v) => Ok(v),
                    Err(err) if !route.model.is_empty() => {
                        crate::log::line(format!("voice: {err}; trying {}", route.model));
                        crate::claude::voice_turn(&route.model, &system, &self.messages, &tools).await
                    }
                    Err(err) => Err(err),
                }
            });
            let turn = match turn {
                Ok(t) => t,
                Err(err) => {
                    crate::log::line(format!("voice: Claude turn failed: {err}"));
                    if self.messages.last().is_some_and(|m| m["content"].is_string()) {
                        self.messages.pop();
                    }
                    let short: String = err.chars().take(160).collect();
                    return Some(Reply { text: String::new(), acted, error: (!acted).then_some(short) });
                }
            };
            let content = turn["content"].as_array().cloned().unwrap_or_default();
            self.messages.push(json!({ "role": "assistant", "content": content.clone() }));
            let text: String = content.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join(" ");
            if !text.trim().is_empty() {
                spoken = text;
            }
            let stop = turn["stop_reason"].as_str().unwrap_or("end_turn");
            if stop == "pause_turn" {
                continue;
            }
            let uses: Vec<&Value> = content.iter().filter(|b| b["type"] == "tool_use").collect();
            if stop != "tool_use" || uses.is_empty() {
                break;
            }
            let mut results = Vec::new();
            let mut pending_images = Vec::new();
            for u in uses {
                let name = u["name"].as_str().unwrap_or("");
                let (result, img_opt, did) = if name == "desktop_screenshot" {
                    crate::desktop_control::tool_screenshot_with_image(app)
                } else {
                    let (r, d) = super::run_tool(app, name, &u["input"]);
                    (r, None, d)
                };
                acted |= did;
                results.push(json!({ "type": "tool_result", "tool_use_id": u["id"], "content": result }));
                if let Some(b64) = img_opt {
                    pending_images.push(json!({
                        "type": "image",
                        "source": { "type": "base64", "media_type": "image/png", "data": b64 }
                    }));
                }
            }
            if !pending_images.is_empty() {
                let mut combined = results;
                combined.extend(pending_images);
                self.messages.push(json!({ "role": "user", "content": combined }));
            } else {
                self.messages.push(json!({ "role": "user", "content": results }));
            }
            spoken.clear();
        }
        self.repair();
        Some(Reply { text: spoken_text(&spoken), acted, error: None })
    }

    fn respond_local_server(
        &mut self,
        app: &AppHandle,
        settings: &crate::settings::Settings,
        server_id: &str,
        model: &str,
        system: &str,
        include_visual: bool,
    ) -> Option<Reply> {
        let srv = crate::local_chat::server(settings, server_id)?;
        let oa_tools = openai_tools(include_visual);
        let mut acted = false;
        let mut spoken = String::new();
        for _ in 0..8 {
            let msg = match tauri::async_runtime::block_on(crate::local_chat::voice_turn(
                &srv,
                model,
                system,
                &self.messages,
                &oa_tools,
            )) {
                Ok(m) => m,
                Err(err) => {
                    crate::log::line(format!("voice: {server_id} turn failed: {err}"));
                    if self.messages.last().is_some_and(|m| m["role"] == "user" && m["content"].is_string()) {
                        self.messages.pop();
                    }
                    let short: String = err.chars().take(160).collect();
                    return Some(Reply { text: String::new(), acted, error: (!acted).then_some(short) });
                }
            };
            if let Some(text) = msg["content"].as_str() {
                spoken = text.trim().to_string();
            }
            let tool_calls = msg["tool_calls"].as_array().cloned().unwrap_or_default();
            if tool_calls.is_empty() {
                if !spoken.is_empty() {
                    self.messages.push(json!({ "role": "assistant", "content": spoken }));
                }
                break;
            }
            self.messages.push(msg);
            let mut pending_images = Vec::new();
            for tc in tool_calls {
                let name = tc["function"]["name"].as_str().unwrap_or("");
                let args_str = tc["function"]["arguments"].as_str().unwrap_or("{}");
                let args: Value = serde_json::from_str(args_str).unwrap_or_else(|_| json!({}));
                let (result, img_opt, did) = if name == "desktop_screenshot" {
                    crate::desktop_control::tool_screenshot_with_image(app)
                } else {
                    let (r, d) = super::run_tool(app, name, &args);
                    (r, None, d)
                };
                acted |= did;
                self.messages.push(json!({
                    "role": "tool",
                    "tool_call_id": tc["id"],
                    "content": result,
                }));
                if let Some(b64) = img_opt {
                    pending_images.push(b64);
                }
            }
            for b64 in pending_images {
                self.messages.push(json!({
                    "role": "user",
                    "content": [
                        { "type": "text", "text": "Here is the captured screenshot of the user's screen." },
                        { "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{b64}") } }
                    ]
                }));
            }
            spoken.clear();
        }
        Some(Reply { text: spoken_text(&spoken), acted, error: None })
    }

    fn respond_openai_compat(
        &mut self,
        app: &AppHandle,
        provider_id: &str,
        model: &str,
        system: &str,
        include_visual: bool,
    ) -> Option<Reply> {
        let oa_tools = openai_tools(include_visual);
        let mut acted = false;
        let mut spoken = String::new();
        for _ in 0..8 {
            let msg = match tauri::async_runtime::block_on(crate::openai_compat::voice_turn(
                provider_id,
                model,
                system,
                &self.messages,
                &oa_tools,
            )) {
                Ok(m) => m,
                Err(err) => {
                    crate::log::line(format!("voice: {provider_id} turn failed: {err}"));
                    if self.messages.last().is_some_and(|m| m["role"] == "user" && m["content"].is_string()) {
                        self.messages.pop();
                    }
                    let short: String = err.chars().take(160).collect();
                    return Some(Reply { text: String::new(), acted, error: (!acted).then_some(short) });
                }
            };
            if let Some(text) = msg["content"].as_str() {
                spoken = text.trim().to_string();
            }
            let tool_calls = msg["tool_calls"].as_array().cloned().unwrap_or_default();
            if tool_calls.is_empty() {
                if !spoken.is_empty() {
                    self.messages.push(json!({ "role": "assistant", "content": spoken }));
                }
                break;
            }
            self.messages.push(msg);
            let mut pending_images = Vec::new();
            for tc in tool_calls {
                let name = tc["function"]["name"].as_str().unwrap_or("");
                let args_str = tc["function"]["arguments"].as_str().unwrap_or("{}");
                let args: Value = serde_json::from_str(args_str).unwrap_or_else(|_| json!({}));
                let (result, img_opt, did) = if name == "desktop_screenshot" {
                    crate::desktop_control::tool_screenshot_with_image(app)
                } else {
                    let (r, d) = super::run_tool(app, name, &args);
                    (r, None, d)
                };
                acted |= did;
                self.messages.push(json!({
                    "role": "tool",
                    "tool_call_id": tc["id"],
                    "content": result,
                }));
                if let Some(b64) = img_opt {
                    pending_images.push(b64);
                }
            }
            for b64 in pending_images {
                self.messages.push(json!({
                    "role": "user",
                    "content": [
                        { "type": "text", "text": "Here is the captured screenshot of the user's screen." },
                        { "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{b64}") } }
                    ]
                }));
            }
            spoken.clear();
        }
        Some(Reply { text: spoken_text(&spoken), acted, error: None })
    }

    /// Keeps the last exchanges, never cutting between a tool call and its result.
    fn trim(&mut self) {
        if self.messages.len() <= 24 {
            return;
        }
        let mut cut = self.messages.len() - 24;
        while cut < self.messages.len() && !(self.messages[cut]["role"] == "user" && self.messages[cut]["content"].is_string()) {
            cut += 1;
        }
        self.messages.drain(..cut.min(self.messages.len() - 1));
    }

    /// The API refuses a history ending on a tool call with no result after it.
    fn repair(&mut self) {
        let Some(last) = self.messages.last() else { return };
        if last["role"] != "assistant" {
            return;
        }
        let calls = last["content"].as_array().is_some_and(|c| c.iter().any(|b| b["type"] == "tool_use"));
        if calls {
            self.messages.pop();
        }
    }
}

/// What the model wrote, ready to be said: `<think>` blocks, citations and markdown left out.
pub fn spoken_text(text: &str) -> String {
    let text = crate::local_chat::filter_thinking_blocks(text);
    let mut out = String::with_capacity(text.len());
    let mut skip = 0;
    for c in text.chars() {
        match c {
            '[' => skip += 1,
            ']' if skip > 0 => skip -= 1,
            '*' | '#' | '`' | '_' if skip == 0 => {}
            _ if skip == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_and_citations_are_not_read_aloud() {
        assert_eq!(spoken_text("**Done** — Stripe [1] is in the island."), "Done — Stripe is in the island.");
        assert_eq!(spoken_text("  Il fait  20 °C à Bordeaux. "), "Il fait 20 °C à Bordeaux.");
        assert_eq!(spoken_text("<think>internal reasoning</think>Here is the answer."), "Here is the answer.");
    }

    #[test]
    fn every_tool_has_a_schema() {
        for tool in tools(true) {
            assert!(tool["name"].is_string());
            assert!(tool.get("input_schema").is_some() || tool["type"] == "web_search_20250305");
        }
    }
}

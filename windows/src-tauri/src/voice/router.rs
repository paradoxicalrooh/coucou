//! Built-in 2-Tier Rust Command Router for Voice & Assistant requests.
//!
//! Tier 0 (< 1 ms, zero network): Deterministic fast-path for obvious local actions
//! (media play/pause/next/prev/volume, app launch hints) so users running slow
//! reasoning models (e.g. Nemotron Ultra on OpenRouter or local 32B Ollama) still
//! get instant response for everyday commands.
//!
//! Tier 1: Provider & model resolution (`ollama`, `lmstudio`, `custom`, `openrouter`,
//! `google`, `openai`, `anthropic`) with explicit **Multimodal vs. Text-Only Gate**
//! (disables screen capture and visual desktop tools when a text-only model is chosen).

use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::{local_chat, openai_compat, secrets, settings::Settings, Shared};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteRole {
    Voice,
    Control,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteTarget {
    pub provider_id: String,
    pub model: String,
    pub is_local_server: bool,
    pub is_multimodal: bool,
    pub limited_text_only: bool,
    pub used_fallback: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FastPath {
    Tool {
        name: &'static str,
        args: Value,
        spoken_ok: &'static str,
    },
}

/// Checks if text asks for visual screen reading or GUI desktop automation.
pub fn needs_visual_desktop(text: &str) -> bool {
    let q = text.to_lowercase();
    const CUES: &[&str] = &[
        "screen",
        "screenshot",
        "what do you see",
        "on my monitor",
        "on my display",
        "click ",
        "tap ",
        "double click",
        "right click",
        "scroll ",
        "press ",
        "hotkey",
        "type ",
        "fill out",
        "select ",
        "focus window",
        "ui tree",
        "on screen",
        "read the screen",
    ];
    CUES.iter().any(|c| q.contains(c))
}

/// Tier 0: deterministic fast-path commands (~0 ms, never touches any LLM).
pub fn try_fast_path(transcript: &str) -> Option<FastPath> {
    let q = transcript
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .to_lowercase();

    match q.as_str() {
        "pause" | "pause music" | "pause the music" | "pause playback" | "play"
        | "play music" | "resume music" | "resume playback" | "play pause"
        | "gana band karo" | "music band karo" | "gana roko" | "gaana chalao" | "music chalao" => {
            Some(FastPath::Tool {
                name: "music",
                args: json!({ "action": "play_pause" }),
                spoken_ok: "Done.",
            })
        }
        "next" | "next song" | "next track" | "skip song" | "skip track" | "agla gana" | "agla gaana" => {
            Some(FastPath::Tool {
                name: "music",
                args: json!({ "action": "next" }),
                spoken_ok: "Skipped.",
            })
        }
        "previous" | "previous song" | "previous track" | "last song" | "pichla gana" | "pichhla gaana" => Some(FastPath::Tool {
            name: "music",
            args: json!({ "action": "previous" }),
            spoken_ok: "Previous track.",
        }),
        "stop" | "stop music" => Some(FastPath::Tool {
            name: "music",
            args: json!({ "action": "play_pause" }),
            spoken_ok: "Paused.",
        }),
        _ => {
            let app_target = q
                .strip_prefix("open ")
                .or_else(|| q.strip_prefix("launch "))
                .or_else(|| q.strip_suffix(" kholo"))
                .or_else(|| q.strip_suffix(" chalu karo"));
            if let Some(rest) = app_target {
                let target = rest.trim();
                // Single to three-word clean app name without multi-clause sentences.
                if !target.is_empty()
                    && target.split_whitespace().count() <= 3
                    && !target.contains(" and ")
                    && !target.contains(" aur ")
                {
                    return Some(FastPath::Tool {
                        name: "open_app",
                        args: json!({ "name": target }),
                        spoken_ok: "Opened.",
                    });
                }
            }
            None
        }
    }
}

/// Resolves active voice brain provider + exact `chat_models[provider]` + multimodal status.
pub fn resolve_route(settings: &Settings, fast_model_override: &str) -> RouteTarget {
    resolve_route_for(settings, RouteRole::Voice, fast_model_override)
}

/// Resolves provider + model + multimodal status for a specific role (`Voice` or `Control`),
/// falling back to the active Chat provider/model when the role override is empty.
pub fn resolve_route_for(settings: &Settings, role: RouteRole, fast_model_override: &str) -> RouteTarget {
    let (role_provider, role_model) = if settings.use_single_model {
        ("", "")
    } else {
        match role {
            RouteRole::Voice => (settings.voice_provider.trim(), settings.voice_model.trim()),
            RouteRole::Control => (settings.control_provider.trim(), settings.control_model.trim()),
        }
    };
    let effective_provider = if role_provider.is_empty() {
        settings.chat_provider.as_str()
    } else {
        role_provider
    };
    let model_for = |pid: &str| -> String {
        if !settings.use_single_model
            && role == RouteRole::Voice
            && role_model.is_empty()
            && !fast_model_override.trim().is_empty()
        {
            return fast_model_override.trim().to_string();
        }
        if !role_model.is_empty() && (role_provider.is_empty() || pid == effective_provider) {
            return role_model.to_string();
        }
        if pid == "anthropic" {
            if settings.model.trim().is_empty() {
                "claude-haiku-4-5".into()
            } else {
                settings.model.clone()
            }
        } else {
            settings.chat_models.get(pid).cloned().unwrap_or_default()
        }
    };

    let build = |pid: &str, model: String, is_local: bool, used_fallback: bool, fallback_reason: Option<String>| -> RouteTarget {
        let effective_model = if model.trim().is_empty() {
            openai_compat::provider(pid)
                .map(|p| p.default_model.to_string())
                .unwrap_or_default()
        } else {
            model
        };
        let is_multimodal = openai_compat::is_multimodal_model(pid, &effective_model);
        RouteTarget {
            provider_id: pid.to_string(),
            model: effective_model,
            is_local_server: is_local,
            is_multimodal,
            limited_text_only: !is_multimodal,
            used_fallback,
            fallback_reason,
        }
    };

    match effective_provider {
        "ollama" | "lmstudio" | "custom" => {
            if let Some(srv) = local_chat::server(settings, effective_provider) {
                if !srv.url.trim().is_empty() {
                    return build(effective_provider, model_for(effective_provider), true, false, None);
                }
            }
        }
        "openai" | "google" | "openrouter" => {
            if let Some(p) = openai_compat::provider(effective_provider) {
                if secrets::present(p.key) {
                    return build(p.id, model_for(p.id), false, false, None);
                }
            }
        }
        "anthropic" => {
            if secrets::present(crate::claude::KEY) {
                return build("anthropic", model_for("anthropic"), false, false, None);
            }
        }
        _ => {}
    }

    let reason = Some(format!("No key or server configured for {effective_provider}"));
    if secrets::present(crate::claude::KEY) {
        return build("anthropic", model_for("anthropic"), false, true, reason);
    }
    for p in openai_compat::PROVIDERS {
        if secrets::present(p.key) {
            return build(p.id, settings.chat_models.get(p.id).cloned().unwrap_or_default(), false, true, reason);
        }
    }
    for sid in ["ollama", "lmstudio", "custom"] {
        if let Some(srv) = local_chat::server(settings, sid) {
            if !srv.url.trim().is_empty() {
                return build(sid, settings.chat_models.get(sid).cloned().unwrap_or_default(), true, true, reason);
            }
        }
    }
    build("anthropic", settings.model.clone(), false, effective_provider != "anthropic", reason)
}

/// Returns `(transport, live_driver, live_model, summary)` tailored honestly to the chosen provider.
/// Providers without a native bidirectional audio WebSocket use `"standard"` (STT -> Brain -> TTS).
pub fn recommend_transport_for(provider_id: &str) -> (&'static str, &'static str, &'static str, &'static str) {
    match provider_id.trim().to_ascii_lowercase().as_str() {
        "google" => (
            "live",
            "gemini_live",
            "gemini-2.5-flash-native-audio-preview-09-2025",
            "Gemini Live enabled (native voice + vision + control in 1 WebSocket).",
        ),
        "openai" => (
            "live",
            "openai_realtime",
            "gpt-4o-realtime-preview",
            "OpenAI Realtime enabled (native bidirectional audio + tools).",
        ),
        _ => (
            "standard",
            "",
            "",
            "This provider has no native audio WebSocket; configured Standard (STT -> Brain -> TTS).",
        ),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecommendedTransport {
    pub transport: String,
    pub live_driver: String,
    pub live_model: String,
    pub message: String,
}

#[tauri::command]
pub fn voice_apply_recommended(app: AppHandle, provider_id: Option<String>) -> RecommendedTransport {
    let pid = provider_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            app.try_state::<Shared>()
                .map(|s| s.settings.lock().unwrap().chat_provider.clone())
                .unwrap_or_else(|| "anthropic".into())
        });
    let (transport, driver, model, msg) = recommend_transport_for(&pid);
    if let Some(flow) = crate::flow::get(&app) {
        let mut store = flow.store.lock().unwrap();
        store.prefs.voice_transport = transport.to_string();
        if !driver.is_empty() {
            store.prefs.live_driver = driver.to_string();
        }
        if !model.is_empty() {
            store.prefs.live_model = model.to_string();
        }
        if transport == "live" {
            store.prefs.live_screen_share = true;
        }
        let _ = store.save_prefs();
    }
    RecommendedTransport {
        transport: transport.to_string(),
        live_driver: driver.to_string(),
        live_model: model.to_string(),
        message: msg.to_string(),
    }
}

#[tauri::command]
pub fn voice_route_info(app: AppHandle, role: Option<String>) -> RouteTarget {
    let settings = app
        .try_state::<Shared>()
        .map(|s| s.settings.lock().unwrap().clone())
        .unwrap_or_default();
    let fast = crate::flow::get(&app)
        .map(|f| f.store.lock().unwrap().prefs.router_fast_model.clone())
        .unwrap_or_default();
    let target_role = match role.as_deref() {
        Some("control") => RouteRole::Control,
        _ => RouteRole::Voice,
    };
    resolve_route_for(&settings, target_role, &fast)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_path_handles_instant_commands_without_llm() {
        assert!(matches!(try_fast_path("pause music!"), Some(FastPath::Tool { name: "music", .. })));
        assert!(matches!(try_fast_path("Next Track"), Some(FastPath::Tool { name: "music", .. })));
        assert!(matches!(try_fast_path("open Spotify"), Some(FastPath::Tool { name: "open_app", .. })));
        assert!(try_fast_path("open Firefox and search for Rust docs").is_none());
        assert!(try_fast_path("what is the capital of France").is_none());
    }

    #[test]
    fn resolves_ollama_and_flags_text_only_limited_mode() {
        let mut s = Settings::default();
        s.chat_provider = "ollama".into();
        s.ollama_url = "http://127.0.0.1:11434".into();
        s.chat_models.insert("ollama".into(), "deepseek-r1:8b".into());
        let route = resolve_route(&s, "");
        assert_eq!(route.provider_id, "ollama");
        assert_eq!(route.model, "deepseek-r1:8b");
        assert!(route.is_local_server);
        assert!(!route.is_multimodal);
        assert!(route.limited_text_only);
    }

    #[test]
    fn resolves_gemma3_and_gemini_as_multimodal() {
        let mut s = Settings::default();
        s.chat_provider = "ollama".into();
        s.ollama_url = "http://127.0.0.1:11434".into();
        s.chat_models.insert("ollama".into(), "gemma3:4b".into());
        let route = resolve_route(&s, "");
        assert!(route.is_multimodal);
        assert!(!route.limited_text_only);
    }

    #[test]
    fn single_model_mode_ignores_per_role_overrides() {
        let mut s = Settings::default();
        s.use_single_model = true;
        s.chat_provider = "ollama".into();
        s.ollama_url = "http://127.0.0.1:11434".into();
        s.chat_models.insert("ollama".into(), "gemma3:4b".into());
        s.voice_provider = "openai".into();
        s.voice_model = "gpt-4o-mini".into();
        s.control_provider = "openrouter".into();
        s.control_model = "deepseek/deepseek-r1".into();

        let vr = resolve_route_for(&s, RouteRole::Voice, "ignored-fast");
        let cr = resolve_route_for(&s, RouteRole::Control, "");
        assert_eq!(vr.provider_id, "ollama");
        assert_eq!(vr.model, "gemma3:4b");
        assert_eq!(cr.provider_id, "ollama");
        assert_eq!(cr.model, "gemma3:4b");
    }

    #[test]
    fn recommend_transport_is_provider_agnostic() {
        let (t, d, m, _) = recommend_transport_for("google");
        assert_eq!(t, "live");
        assert_eq!(d, "gemini_live");
        assert!(m.contains("gemini"));

        let (t, d, m, _) = recommend_transport_for("openai");
        assert_eq!(t, "live");
        assert_eq!(d, "openai_realtime");
        assert!(m.contains("realtime"));

        for other in ["anthropic", "openrouter", "ollama", "lmstudio", "custom"] {
            let (t, d, _, _) = recommend_transport_for(other);
            assert_eq!(t, "standard");
            assert!(d.is_empty());
        }
    }
}

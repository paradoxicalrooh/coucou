//! Provider-agnostic Bidirectional Live Audio engine:
//! supports Google Gemini Live (`BidiGenerateContent`), OpenAI Realtime (`v1/realtime`),
//! and custom OpenAI-Realtime-compatible WebSocket endpoints.
//!
//! Aligned with DeskDive:
//! - Header auth (`x-goog-api-key`) instead of leaking keys in URL query strings.
//! - Modern `realtimeInput.audio`, `realtimeInput.video`, `realtimeInput.text`, `audioStreamEnd`.
//! - `EchoGate` playback-vs-mic suppression (default ON for speakers; toggle OFF for headphones).
//! - Explicit BCP-47 `languageCodes` (default `["en-IN", "hi-IN"]`) to stop phantom scripts.
//! - `goAway` & `toolCallCancellation` lifecycle handling + dirty-screen frame gating.
//! - Unified Pause / Resume / Mute / Stop via shared atomics from the smart ● / ■ button.

pub mod audio_out;
pub mod echo;
pub mod gemini;
pub mod openai_realtime;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::version::{TLS12, TLS13};
use tokio_rustls::rustls::{crypto::ring as ring_provider, ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

use crate::flow::pill;
use crate::speech::audio;
use crate::{openai_compat, secrets, Shared};

const IDLE_DISCONNECT_SECS: Duration = Duration::from_secs(120);

trait LiveIo: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> LiveIo for T {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveDriverKind {
    GeminiLive,
    OpenAiRealtime,
    CustomWs,
}

impl LiveDriverKind {
    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "openai_realtime" => Self::OpenAiRealtime,
            "custom_ws" => Self::CustomWs,
            _ => Self::GeminiLive,
        }
    }
}

pub fn is_ready(app: &AppHandle) -> bool {
    let (driver, custom_url) = crate::flow::get(app)
        .map(|f| {
            let p = &f.store.lock().unwrap().prefs;
            (LiveDriverKind::parse(&p.live_driver), p.live_custom_url.clone())
        })
        .unwrap_or((LiveDriverKind::GeminiLive, String::new()));
    match driver {
        LiveDriverKind::GeminiLive => {
            secrets::present("live-api-key") || secrets::present("google-api-key")
        }
        LiveDriverKind::OpenAiRealtime => {
            secrets::present("live-api-key") || secrets::present("openai-api-key")
        }
        LiveDriverKind::CustomWs => !custom_url.trim().is_empty(),
    }
}

fn tls_config() -> Arc<ClientConfig> {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = ClientConfig::builder_with_provider(Arc::new(ring_provider::default_provider()))
        .with_protocol_versions(&[&TLS13, &TLS12])
        .expect("ring supports TLS 1.2 and 1.3")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(cfg)
}

fn pcm16_le_bytes(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
    out
}

/// Extracts JSON text from either a WebSocket Text or Binary frame.
fn ws_json_text(msg: &Message) -> Option<std::borrow::Cow<'_, str>> {
    match msg {
        Message::Text(txt) => Some(std::borrow::Cow::Borrowed(txt.as_str())),
        Message::Binary(bin) => std::str::from_utf8(bin).ok().map(std::borrow::Cow::Borrowed),
        _ => None,
    }
}

/// UTF-8 safe tail slice by character count (avoids panicking on Devanagari/CJK boundaries).
fn tail_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    s.chars().skip(count - max_chars).collect()
}

/// Safe compact tool-argument log line (masks typed text content to length only).
fn summarize_tool_args(name: &str, args: &Value) -> String {
    match name {
        "click" | "hover" => {
            if let Some(id) = args["id"].as_str().or_else(|| args["element_id"].as_str()) {
                format!("(id={id})")
            } else if let Some(pt) = args.get("point") {
                format!("(point={pt})")
            } else {
                String::new()
            }
        }
        "type" => format!("(text_len={})", args["text"].as_str().unwrap_or("").chars().count()),
        "key" => {
            let list: Vec<&str> = args["chord"]
                .as_array()
                .or_else(|| args["keys"].as_array())
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            format!("(chord={list:?})")
        }
        "scroll" => format!("(delta={})", args["delta"].as_i64().unwrap_or(0)),
        "desktop_action" => {
            let kind = args["kind"].as_str().unwrap_or("");
            if let Some(keys) = args["keys"].as_array() {
                let list: Vec<&str> = keys.iter().filter_map(Value::as_str).collect();
                format!("(kind={kind}, keys={list:?})")
            } else if let Some(txt) = args["text"].as_str() {
                format!("(kind={kind}, text_len={})", txt.chars().count())
            } else if let Some(pt) = args.get("point") {
                format!("(kind={kind}, point={pt})")
            } else {
                format!("(kind={kind})")
            }
        }
        "open_app" => format!("(name={})", args["name"].as_str().unwrap_or("")),
        "music" => format!("(action={})", args["action"].as_str().unwrap_or("")),
        _ => String::new(),
    }
}

/// Cheap frame digest to avoid re-uploading identical static screens.
fn frame_digest(b64: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b64.len().hash(&mut h);
    let bytes = b64.as_bytes();
    let step = (bytes.len() / 256).max(1);
    let mut i = 0;
    while i < bytes.len() {
        bytes[i].hash(&mut h);
        i += step;
    }
    h.finish()
}

pub fn base64_decode(input: &str) -> Vec<u8> {
    let table = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    for chunk in bytes.chunks(4) {
        if chunk.len() < 2 {
            break;
        }
        let Some(a) = table(chunk[0]) else { continue };
        let Some(b) = table(chunk[1]) else { continue };
        out.push(((a << 2) | (b >> 4)) as u8);
        if chunk.len() > 2 && chunk[2] != b'=' {
            if let Some(c) = table(chunk[2]) {
                out.push((((b & 0x0f) << 4) | (c >> 2)) as u8);
                if chunk.len() > 3 && chunk[3] != b'=' {
                    if let Some(d) = table(chunk[3]) {
                        out.push((((c & 0x03) << 6) | d) as u8);
                    }
                }
            }
        }
    }
    out
}

fn live_tools(include_desktop_visual: bool, delegate_model_label: Option<&str>) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "pills",
            "description": "List or switch Coucou notch pills.",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add", "remove", "set_main", "list"] },
                    "names": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "music",
            "description": "Control media playback (play_pause, next, previous, set_volume, search).",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["play_pause", "next", "previous", "set_volume", "search"] },
                    "query": { "type": "string" },
                    "volume": { "type": "integer" }
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "open_app",
            "description": "Launch a desktop application by name.",
            "parameters": {
                "type": "object",
                "properties": { "name": { "type": "string" } },
                "required": ["name"]
            }
        }),
        json!({
            "name": "pc_status",
            "description": "Read current PC vitals and health alerts: CPU %, RAM %, free disk space, battery %, top 3 RAM apps, and temp size.",
            "parameters": { "type": "object", "properties": {} }
        }),
    ];
    if include_desktop_visual {
        tools.push(json!({
            "name": "inspect",
            "description": "Read viewport-ranked UI Automation element IDs (e1..eN) and return a single screenshot with numbered colored Set-of-Marks boxes painted on each element. Always call BEFORE clicking any visual target.",
            "parameters": { "type": "object", "properties": {} }
        }));
        tools.push(json!({
            "name": "hover",
            "description": "Move the mouse cursor WITHOUT clicking to verify aim or when asked not to click. Returns the real UI element under the cursor plus a zoomed crosshair reticle crop.",
            "parameters": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Element ID from inspect (e.g. \"e12\")." },
                    "point": {
                        "type": "object",
                        "description": "Fallback normalized coordinates in [0,1].",
                        "properties": {
                            "x": { "type": "number" },
                            "y": { "type": "number" }
                        },
                        "required": ["x", "y"]
                    }
                }
            }
        }));
        tools.push(json!({
            "name": "click",
            "description": "Click a UI element. Read the colored box number from the latest inspect screenshot and pass `id` (e.g. \"e42\"). Raw `point` {x,y} in [0,1] requires a recent inspect and NEVER accepts pixels or [0,1000].",
            "parameters": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Element ID from the latest inspect output (e.g. \"e1\")." },
                    "point": {
                        "type": "object",
                        "description": "Fallback normalized coordinates in [0,1] on each axis (never pixels).",
                        "properties": {
                            "x": { "type": "number" },
                            "y": { "type": "number" }
                        },
                        "required": ["x", "y"]
                    },
                    "button": { "type": "string", "enum": ["left", "right"] },
                    "count": { "type": "integer", "description": "1 for single click, 2 for double click." },
                    "label": { "type": "string", "description": "Short label of the target control for safety checks." }
                }
            }
        }));
        tools.push(json!({
            "name": "type",
            "description": "Type text into the currently focused control.",
            "parameters": {
                "type": "object",
                "properties": {
                    "text": { "type": "string" }
                },
                "required": ["text"]
            }
        }));
        tools.push(json!({
            "name": "key",
            "description": "Press a key or keyboard shortcut chord as an array of key names, e.g. [\"win\", \"d\"], [\"ctrl\", \"t\"], [\"enter\"]. Never use Ctrl+D to minimize windows.",
            "parameters": {
                "type": "object",
                "properties": {
                    "chord": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["chord"]
            }
        }));
        tools.push(json!({
            "name": "scroll",
            "description": "Scroll the mouse wheel. `delta` is whole wheel ticks in -20..20 (negative scrolls down, positive scrolls up; 3 small, 8 page).",
            "parameters": {
                "type": "object",
                "properties": {
                    "delta": { "type": "integer" }
                },
                "required": ["delta"]
            }
        }));
        if let Some(label) = delegate_model_label {
            tools.push(json!({
                "name": "delegate_pc_task",
                "description": format!("Delegate a complex multi-step GUI task to the dedicated Computer & MCP model ({label}) while keeping voice responsive. Use for multi-step workflows (e.g. searching, filling forms, reading documents); use inspect/click/type/key/scroll directly for quick single actions."),
                "parameters": {
                    "type": "object",
                    "properties": {
                        "goal": { "type": "string", "description": "Clear goal for the Computer & MCP agent." }
                    },
                    "required": ["goal"]
                }
            }));
        }
    }
    tools
}

struct ToolOutcome {
    id: String,
    name: String,
    result: String,
    post_frame: Option<(&'static str, String)>,
    elapsed_ms: u128,
}

fn live_view(
    phase: &str,
    heard: String,
    answer: String,
    paused: bool,
    muted: bool,
    pc_armed: bool,
) -> super::VoiceView {
    super::VoiceView {
        phase: phase.into(),
        heard,
        answer,
        paused,
        muted,
        pc_armed,
        action: None,
    }
}

fn fail_live(app: &AppHandle, msg: String) {
    crate::log::line(format!("voice live: {msg}"));
    super::show(
        app,
        Some(live_view(
            "speaking",
            crate::i18n::t("Live session"),
            msg,
            false,
            false,
            super::is_pc_armed(app),
        )),
    );
    std::thread::sleep(Duration::from_secs(4));
    pill::update(app, |s| s.voice = None);
}

pub fn run(
    app: AppHandle,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
) {
    let (driver, model, custom_url, mic, screen_share_pref, stt_language, echo_gate_on) =
        crate::flow::get(&app)
            .map(|f| {
                let p = &f.store.lock().unwrap().prefs;
                (
                    LiveDriverKind::parse(&p.live_driver),
                    p.live_model.clone(),
                    p.live_custom_url.clone(),
                    p.mic.clone(),
                    p.live_screen_share,
                    p.stt_language.clone(),
                    p.echo_gate,
                )
            })
            .unwrap_or((
                LiveDriverKind::GeminiLive,
                "gemini-2.5-flash-native-audio-preview-09-2025".into(),
                String::new(),
                String::new(),
                false,
                "en_hi".into(),
                true,
            ));

    let desktop_enabled = app
        .try_state::<Shared>()
        .map(|s| s.settings.lock().unwrap().desktop_control.enabled)
        .unwrap_or(false);
    let provider_hint = match driver {
        LiveDriverKind::GeminiLive => "google",
        LiveDriverKind::OpenAiRealtime => "openai",
        LiveDriverKind::CustomWs => "custom",
    };
    let is_multimodal = driver == LiveDriverKind::CustomWs
        || openai_compat::is_multimodal_model(provider_hint, &model);
    let include_visual = desktop_enabled && is_multimodal;

    // Header auth for Gemini Live (`x-goog-api-key`) keeps keys out of URL strings & logs.
    let (ws_url, bearer_opt, google_key_opt): (String, Option<String>, Option<String>) = match driver
    {
        LiveDriverKind::GeminiLive => {
            let Some(key) = secrets::get("live-api-key").or_else(|| secrets::get("google-api-key"))
            else {
                fail_live(
                    &app,
                    crate::i18n::t("Missing Google / Live API key in Voice & Live settings."),
                );
                return;
            };
            (gemini::endpoint_url().to_string(), None, Some(key))
        }
        LiveDriverKind::OpenAiRealtime => {
            let Some(key) = secrets::get("live-api-key").or_else(|| secrets::get("openai-api-key"))
            else {
                fail_live(
                    &app,
                    crate::i18n::t("Missing OpenAI / Live API key in Voice & Live settings."),
                );
                return;
            };
            (openai_realtime::endpoint_url("", &model), Some(key), None)
        }
        LiveDriverKind::CustomWs => {
            let url = custom_url.trim().to_string();
            if url.is_empty() {
                fail_live(&app, crate::i18n::t("Missing Custom Realtime WebSocket URL."));
                return;
            }
            let key = secrets::get("live-api-key").or_else(|| secrets::get("openai-compatible-key"));
            (url, key, None)
        }
    };

    super::show(
        &app,
        Some(live_view(
            "listening",
            crate::i18n::t("Connecting Live…"),
            String::new(),
            false,
            false,
            include_visual,
        )),
    );

    let app_async = app.clone();
    let connect_started = Instant::now();
    crate::log::line(format!(
        "voice live: connecting (driver={driver:?}, model={model}, lang={stt_language}, echo_gate={echo_gate_on}, screen_share={screen_share_pref}, visual={include_visual})"
    ));

    tauri::async_runtime::block_on(async move {
        let app = app_async;
        let Ok(parsed_url) = reqwest::Url::parse(&ws_url) else {
            fail_live(&app, "Invalid Live WebSocket URL.".into());
            return;
        };
        let Some(host) = parsed_url.host_str().map(str::to_string) else {
            fail_live(&app, "Missing Live WebSocket host.".into());
            return;
        };
        let tls = parsed_url.scheme() == "wss";
        let port = parsed_url
            .port_or_known_default()
            .unwrap_or(if tls { 443 } else { 80 });
        let Ok(tcp) = TcpStream::connect((host.as_str(), port)).await else {
            fail_live(&app, format!("Failed to connect to {host}:{port}."));
            return;
        };
        let _ = tcp.set_nodelay(true);
        let io: Box<dyn LiveIo> = if tls {
            let Ok(name) = ServerName::try_from(host.clone()) else {
                fail_live(&app, format!("Invalid TLS server name: {host}"));
                return;
            };
            let Ok(tls_stream) = TlsConnector::from(tls_config()).connect(name, tcp).await else {
                fail_live(&app, format!("TLS handshake failed for {host}."));
                return;
            };
            Box::new(tls_stream)
        } else {
            if !matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1") {
                fail_live(&app, "Refused insecure ws:// to non-loopback host.".into());
                return;
            }
            Box::new(tcp)
        };

        let Ok(mut req) = ws_url.clone().into_client_request() else {
            fail_live(&app, "Invalid WebSocket request.".into());
            return;
        };
        if let Some(key) = google_key_opt.as_deref() {
            if let Ok(val) = key.trim().parse() {
                req.headers_mut().insert("x-goog-api-key", val);
            }
        }
        if let Some(token) = bearer_opt.as_deref() {
            if let Ok(val) = format!("Bearer {token}").parse() {
                req.headers_mut().insert("Authorization", val);
            }
            if driver == LiveDriverKind::OpenAiRealtime {
                if let Ok(beta) = "realtime=v1".parse() {
                    req.headers_mut().insert("OpenAI-Beta", beta);
                }
            }
        }
        let mut ws = match tokio_tungstenite::client_async(req, io).await {
            Ok((ws, _)) => ws,
            Err(err) => {
                fail_live(&app, format!("Live WebSocket upgrade failed: {err}"));
                return;
            }
        };

        let delegate_label: Option<String> = app
            .try_state::<Shared>()
            .and_then(|s| {
                let st = s.settings.lock().unwrap().clone();
                if st.use_single_model || !st.desktop_control.enabled {
                    return None;
                }
                if st.control_provider.trim().is_empty() && st.control_model.trim().is_empty() {
                    return None;
                }
                let ctrl = super::router::resolve_route_for(&st, super::router::RouteRole::Control, "");
                ctrl.is_multimodal.then(|| format!("{}/{}", ctrl.provider_id, ctrl.model))
            });
        let tools = live_tools(include_visual, delegate_label.as_deref());
        let assistant = super::brain::assistant_name(&app);
        let lang_hint = match stt_language.trim().to_ascii_lowercase().as_str() {
            "hi" => "The user speaks Hindi. Ignore background noise and unrelated scripts.",
            "en_in" | "en" => "The user speaks English. Ignore background noise and unrelated scripts.",
            "auto" => "Answer in the language the user speaks. Ignore room noise.",
            _ => "The user speaks English and Hindi (Hinglish). Treat room noise or unrelated scripts as silence.",
        };
        let sys_prompt = crate::desktop_control::context::build_live_system_prompt(
            &assistant,
            lang_hint,
            include_visual,
            delegate_label.as_deref(),
        );
        let setup_json = match driver {
            LiveDriverKind::GeminiLive => {
                gemini::setup_message(&model, &sys_prompt, &tools, &stt_language)
            }
            LiveDriverKind::OpenAiRealtime | LiveDriverKind::CustomWs => {
                openai_realtime::session_update_message(&sys_prompt, &tools)
            }
        };
        if ws.send(Message::Text(setup_json.to_string().into())).await.is_err() {
            fail_live(&app, "Failed to send Live setup message.".into());
            return;
        }

        if driver == LiveDriverKind::GeminiLive {
            let setup_wait = tokio::time::timeout(Duration::from_secs(8), async {
                while let Some(msg) = ws.next().await {
                    match msg {
                        Ok(m @ (Message::Text(_) | Message::Binary(_))) => {
                            let Some(txt) = ws_json_text(&m) else { continue };
                            if let Ok(v) = serde_json::from_str::<Value>(txt.as_ref()) {
                                if v.get("setupComplete").is_some() {
                                    crate::log::line(format!(
                                        "voice live: setupComplete received ({}ms, model={model}, lang={stt_language}, echo_gate={echo_gate_on})",
                                        connect_started.elapsed().as_millis()
                                    ));
                                    return Ok(());
                                }
                                if let Some(err) = v.get("error") {
                                    return Err(format!("Gemini setup error: {err}"));
                                }
                            }
                        }
                        Ok(Message::Close(frame)) => {
                            let reason = frame
                                .map(|f| format!("{} {}", f.code, f.reason))
                                .unwrap_or_else(|| "closed during setup".into());
                            return Err(format!("Gemini closed during setup: {reason}"));
                        }
                        Err(e) => return Err(format!("WebSocket error during setup: {e}")),
                        _ => {}
                    }
                }
                Err("WebSocket closed before setupComplete".into())
            })
            .await;
            match setup_wait {
                Ok(Ok(())) => {}
                Ok(Err(msg)) => {
                    let _ = ws.close(None).await;
                    fail_live(&app, msg);
                    return;
                }
                Err(_) => {
                    let _ = ws.close(None).await;
                    fail_live(
                        &app,
                        format!("Gemini Live setupComplete timed out after 8 s (model={model})."),
                    );
                    return;
                }
            }
        }

        // Open microphone & speaker ONLY AFTER TLS + WebSocket + setupComplete succeed
        // so zero stale noise is buffered during connection handshake.
        let (mic_tx, mut mic_rx) = tokio::sync::mpsc::channel::<Vec<f32>>(64);
        let mic_src = audio::Source::Mic(if mic.is_empty() { None } else { Some(mic) });
        let (mut capture, mic_rate) = match audio::Capture::start_packets_16k(mic_src, mic_tx) {
            Ok(v) => v,
            Err(err) => {
                let _ = ws.close(None).await;
                fail_live(&app, format!("Microphone error: {err}"));
                return;
            }
        };
        crate::log::line(format!(
            "voice live: mic ready ({mic_rate} Hz -> 16000 Hz, 20ms packets)"
        ));
        let audio_out = match audio_out::AudioOut::open() {
            Ok(a) => a,
            Err(err) => {
                capture.stop();
                let _ = ws.close(None).await;
                fail_live(&app, format!("Speaker error: {err}"));
                return;
            }
        };

        super::show(
            &app,
            Some(live_view(
                "listening",
                crate::i18n::t("Listening…"),
                String::new(),
                paused.load(Ordering::Relaxed),
                muted.load(Ordering::Relaxed),
                include_visual,
            )),
        );

        // If a wake phrase carried a trailing command (e.g. "Minerva, open Chrome"), send it immediately.
        if let Some(prompt) = super::take_pending_live_prompt() {
            let trimmed = prompt.trim();
            if !trimmed.is_empty() {
                let first_msg = match driver {
                    LiveDriverKind::GeminiLive => gemini::client_text_message(trimmed),
                    LiveDriverKind::OpenAiRealtime | LiveDriverKind::CustomWs => json!({
                        "type": "conversation.item.create",
                        "item": {
                            "type": "message",
                            "role": "user",
                            "content": [{ "type": "input_text", "text": trimmed }]
                        }
                    }),
                };
                let _ = ws.send(Message::Text(first_msg.to_string().into())).await;
                if driver != LiveDriverKind::GeminiLive {
                    let _ = ws
                        .send(Message::Text(json!({ "type": "response.create" }).to_string().into()))
                        .await;
                }
            }
        }

        let mut last_activity = Instant::now();
        let mut last_screen = Instant::now()
            .checked_sub(Duration::from_secs(5))
            .unwrap_or_else(Instant::now);
        let mut last_screen_digest: Option<u64> = None;
        let mut transcript = String::new();
        let mut user_transcript = String::new();
        let mut turn_finished = false;
        let mut hearing_badge_shown = false;
        let mut was_silenced = false;
        let mut first_mic_logged = false;
        let mut echo_gate = echo::EchoGate::default();
        let mut meter = audio::BandMeter::default();
        let mut cancelled_ids = HashSet::<String>::new();
        let tool_gate = std::sync::Arc::new(std::sync::Mutex::new(()));
        let (tool_tx, mut tool_rx) = tokio::sync::mpsc::unbounded_channel::<ToolOutcome>();
        let mut guard_tick = tokio::time::interval(Duration::from_millis(80));
        guard_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        while !stop.load(Ordering::Relaxed) {
            let is_paused = paused.load(Ordering::Relaxed);
            let is_muted = muted.load(Ordering::Relaxed);
            let is_silenced = is_paused || is_muted;

            if is_silenced && !was_silenced {
                was_silenced = true;
                audio_out.clear();
                echo_gate.interrupted();
                user_transcript.clear();
                transcript.clear();
                hearing_badge_shown = false;
                let end_msg = match driver {
                    LiveDriverKind::GeminiLive => gemini::audio_stream_end_message(),
                    LiveDriverKind::OpenAiRealtime | LiveDriverKind::CustomWs => {
                        openai_realtime::input_audio_buffer_clear_message()
                    }
                };
                let _ = ws.send(Message::Text(end_msg.to_string().into())).await;
                super::clear_bands(&app);
            } else if !is_silenced && was_silenced {
                was_silenced = false;
            }

            tokio::select! {
                biased;
                Some(done) = tool_rx.recv() => {
                    if cancelled_ids.remove(&done.id) {
                        crate::log::line(format!("voice live: dropped cancelled tool result {}", done.name));
                        continue;
                    }
                    crate::log::line(format!(
                        "voice live tool: {} done in {}ms ({})",
                        done.name,
                        done.elapsed_ms,
                        tail_chars(done.result.trim(), 160)
                    ));
                    if let Some((mime, b64)) = done.post_frame {
                        if driver == LiveDriverKind::GeminiLive {
                            let digest = frame_digest(&b64);
                            last_screen_digest = Some(digest);
                            last_screen = Instant::now();
                            let frame = gemini::image_frame_message(&b64, mime);
                            let _ = ws.send(Message::Text(frame.to_string().into())).await;
                        }
                    }
                    match driver {
                        LiveDriverKind::GeminiLive => {
                            let reply = gemini::tool_response_message(&done.id, &done.name, &done.result);
                            let _ = ws.send(Message::Text(reply.to_string().into())).await;
                        }
                        LiveDriverKind::OpenAiRealtime | LiveDriverKind::CustomWs => {
                            let msgs = openai_realtime::tool_output_messages(&done.id, &done.result);
                            for m in msgs {
                                let _ = ws.send(Message::Text(m.to_string().into())).await;
                            }
                        }
                    }
                }
                Some(packet) = mic_rx.recv() => {
                    if is_silenced || packet.is_empty() {
                        continue;
                    }
                    let consumed = audio_out.consumed_24k();
                    let allow_upload = !echo_gate_on || echo_gate.allow_mic_f32_cursor(&packet, consumed);
                    if !allow_upload {
                        continue;
                    }
                    if meter.feed(&packet) {
                        let _ = app.emit_to(pill::LABEL, "pill-bands", meter.levels);
                        if crate::desktop::is_on_desktop(&app) {
                            let _ = app.emit_to(crate::desktop::LABEL, "pill-bands", meter.levels);
                        }
                    }
                    let rms = (packet.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>()
                        / packet.len() as f64)
                        .sqrt();
                    if rms > 0.008 {
                        last_activity = Instant::now();
                    }
                    if rms > 0.02
                        && !audio_out.is_playing()
                        && !hearing_badge_shown
                        && user_transcript.trim().is_empty()
                    {
                        hearing_badge_shown = true;
                        // On-demand webpage/screen snapshot when Computer & MCP is ON
                        // (works even when continuous 3 s liveScreenShare is Off!).
                        if include_visual
                            && driver == LiveDriverKind::GeminiLive
                            && last_screen.elapsed() >= Duration::from_secs(2)
                        {
                            last_screen = Instant::now();
                            if let Ok(Some((mime, img_b64))) =
                                tokio::task::spawn_blocking(crate::desktop_control::capture_realtime_jpeg_base64).await
                            {
                                let digest = frame_digest(&img_b64);
                                if last_screen_digest != Some(digest) {
                                    last_screen_digest = Some(digest);
                                    let frame = gemini::image_frame_message(&img_b64, mime);
                                    let _ = ws.send(Message::Text(frame.to_string().into())).await;
                                }
                            }
                        }
                        super::show(
                            &app,
                            Some(live_view(
                                "listening",
                                crate::i18n::t("Hearing you…"),
                                if turn_finished {
                                    String::new()
                                } else {
                                    tail_chars(transcript.trim(), 220)
                                },
                                false,
                                false,
                                include_visual,
                            )),
                        );
                    }
                    let msg = match driver {
                        LiveDriverKind::GeminiLive => {
                            let pcm = pcm16_le_bytes(&packet);
                            let b64 = crate::claude::base64_for(&pcm);
                            gemini::audio_chunk_message(&b64)
                        }
                        LiveDriverKind::OpenAiRealtime | LiveDriverKind::CustomWs => {
                            let pcm = openai_realtime::resample_16k_to_24k_pcm16(&packet);
                            let b64 = crate::claude::base64_for(&pcm);
                            openai_realtime::audio_append_message(&b64)
                        }
                    };
                    if ws.send(Message::Text(msg.to_string().into())).await.is_err() {
                        break;
                    }
                    if !first_mic_logged {
                        first_mic_logged = true;
                        crate::log::line(format!(
                            "voice live: first mic packet sent ({}ms since connect)",
                            connect_started.elapsed().as_millis()
                        ));
                    }
                }
                incoming = ws.next() => {
                    match incoming {
                        Some(Ok(m @ (Message::Text(_) | Message::Binary(_)))) => {
                            let Some(txt) = ws_json_text(&m) else { continue };
                            let Ok(v) = serde_json::from_str::<Value>(txt.as_ref()) else { continue };
                            last_activity = Instant::now();
                            match driver {
                                LiveDriverKind::GeminiLive => {
                                    let ev = gemini::parse_server_message(&v);
                                    if ev.rotate {
                                        crate::log::line("voice live: server requested goAway rotation");
                                        break;
                                    }
                                    for cid in ev.cancelled_tool_ids {
                                        cancelled_ids.insert(cid);
                                    }
                                    if ev.interrupted {
                                        audio_out.clear();
                                        echo_gate.interrupted();
                                    }
                                    if !ev.input_transcript.is_empty() && !is_silenced {
                                        if turn_finished {
                                            user_transcript.clear();
                                            transcript.clear();
                                            turn_finished = false;
                                            // A fresh spoken turn clears soft yield so explicit new action requests run immediately.
                                            crate::desktop_control::guard::clear_user_yield();
                                        }
                                        for t in ev.input_transcript {
                                            // Instant local voice yes/no resolution when a confirm card is open.
                                            if crate::desktop_control::guard::has_pending_confirm() {
                                                if let Some(allow) = crate::desktop_control::guard::parse_voice_confirmation(&t) {
                                                    crate::log::line(format!("voice live: spoken confirm allow={allow}"));
                                                    if let Some(cid) = crate::desktop_control::guard::resolve_latest_confirm(allow) {
                                                        let _ = app.emit_to(crate::island::WINDOW_LABEL, "approval-expired", format!("desktop:{cid}"));
                                                    }
                                                }
                                            }
                                            user_transcript.push_str(&t);
                                        }
                                        hearing_badge_shown = true;
                                    }
                                    if !is_silenced
                                        && (!ev.output_transcript.is_empty()
                                            || !ev.text_chunks.is_empty()
                                            || !ev.audio_b64.is_empty())
                                    {
                                        if turn_finished {
                                            transcript.clear();
                                            turn_finished = false;
                                        }
                                    }
                                    if let Some(err) = v.get("error") {
                                        fail_live(&app, format!("Live error: {err}"));
                                        break;
                                    }
                                    if !is_silenced {
                                        for b64 in ev.audio_b64 {
                                            let bytes = base64_decode(&b64);
                                            echo_gate.speaker_pcm16_24k_cursor(&bytes);
                                            audio_out.push_pcm16_24k(&bytes);
                                        }
                                        for t in ev.output_transcript {
                                            transcript.push_str(&t);
                                        }
                                        for t in ev.text_chunks {
                                            transcript.push_str(&t);
                                        }
                                    }
                                    for (id, name, args) in ev.tool_calls {
                                        if cancelled_ids.remove(&id) {
                                            crate::log::line(format!("voice live: cancelled tool {name}"));
                                            continue;
                                        }
                                        if paused.load(Ordering::Relaxed) || muted.load(Ordering::Relaxed) {
                                            let reply = gemini::tool_response_message(&id, &name, "Paused or muted by user.");
                                            let _ = ws.send(Message::Text(reply.to_string().into())).await;
                                            continue;
                                        }
                                        let args_summary = summarize_tool_args(&name, &args);
                                        crate::log::line(format!("voice live tool: {name} started {args_summary}"));
                                        let action_label = match name.as_str() {
                                            "open_app" => format!(
                                                "Opening {}…",
                                                args["name"].as_str().unwrap_or("app")
                                            ),
                                            "inspect" | "desktop_inspect" | "desktop_ui_tree" => {
                                                "Checking screen…".to_string()
                                            }
                                            "hover" => "Aiming…".into(),
                                            "click" => "Clicking…".into(),
                                            "type" => "Typing…".into(),
                                            "key" => "Shortcut…".into(),
                                            "scroll" => "Scrolling…".into(),
                                            "desktop_action" => match args["kind"].as_str().unwrap_or("") {
                                                "click" | "double_click" | "right_click" => "Clicking…".into(),
                                                "type" => "Typing…".into(),
                                                "hotkey" => "Shortcut…".into(),
                                                "scroll" => "Scrolling…".into(),
                                                _ => "Controlling PC…".into(),
                                            },
                                            "music" => "Media control…".into(),
                                            _ => name.clone(),
                                        };
                                        let mut v = live_view(
                                            "thinking",
                                            tail_chars(user_transcript.trim(), 140),
                                            tail_chars(transcript.trim(), 220),
                                            false,
                                            is_muted,
                                            include_visual,
                                        );
                                        v.action = Some(action_label);
                                        super::show(&app, Some(v));
                                        let app_t = app.clone();
                                        let tx_t = tool_tx.clone();
                                        let gate_t = tool_gate.clone();
                                        let id_t = id.clone();
                                        let name_t = name.clone();
                                        let args_t = args.clone();
                                        tokio::task::spawn_blocking(move || {
                                            // Serialize tool execution so overlapping click/inspect calls never race.
                                            let _serial = gate_t.lock().unwrap_or_else(|e| e.into_inner());
                                            let t0 = Instant::now();
                                            let (result, post_frame) = if matches!(name_t.as_str(), "inspect" | "desktop_inspect") {
                                                let (out, frame, _) = crate::desktop_control::tool_inspect(&app_t);
                                                (out, frame)
                                            } else if name_t == "hover" {
                                                let (out, crop, _) = crate::desktop_control::tool_hover(&app_t, &args_t);
                                                (out, crop)
                                            } else if name_t == "delegate_pc_task" {
                                                let goal = args_t["goal"].as_str().unwrap_or("").trim().to_string();
                                                let mut brain = super::brain::Brain::default();
                                                let text = brain
                                                    .respond_with_role(&app_t, &goal, super::router::RouteRole::Control)
                                                    .map(|r| {
                                                        if !r.text.is_empty() { r.text } else { r.error.unwrap_or_else(|| "Task completed.".into()) }
                                                    })
                                                    .unwrap_or_else(|| "Delegated task finished.".into());
                                                let jpg = crate::desktop_control::capture_realtime_jpeg_base64();
                                                (text, jpg)
                                            } else {
                                                let (r, acted) = super::run_tool(&app_t, &name_t, &args_t);
                                                let jpg = if acted && matches!(name_t.as_str(), "click" | "type" | "key" | "scroll" | "desktop_action" | "open_app") {
                                                    std::thread::sleep(Duration::from_millis(180));
                                                    crate::desktop_control::capture_realtime_jpeg_base64()
                                                } else {
                                                    None
                                                };
                                                (r, jpg)
                                            };
                                            let _ = tx_t.send(ToolOutcome {
                                                id: id_t,
                                                name: name_t,
                                                result,
                                                post_frame,
                                                elapsed_ms: t0.elapsed().as_millis(),
                                            });
                                        });
                                    }
                                    if ev.turn_complete {
                                        turn_finished = true;
                                        hearing_badge_shown = false;
                                        if !user_transcript.trim().is_empty() {
                                            crate::log::line(format!(
                                                "voice live heard: {}",
                                                user_transcript.trim()
                                            ));
                                        }
                                        if !transcript.trim().is_empty() {
                                            crate::log::line(format!(
                                                "voice live reply: {}",
                                                transcript.trim()
                                            ));
                                        }
                                    }
                                }
                                LiveDriverKind::OpenAiRealtime | LiveDriverKind::CustomWs => {
                                    let ev = openai_realtime::parse_server_message(&v);
                                    if ev.interrupted {
                                        audio_out.clear();
                                        echo_gate.interrupted();
                                    }
                                    if !is_silenced {
                                        if let Some(b64) = ev.audio_b64 {
                                            let bytes = base64_decode(&b64);
                                            echo_gate.speaker_pcm16_24k_cursor(&bytes);
                                            audio_out.push_pcm16_24k(&bytes);
                                        }
                                        if let Some(t) = ev.text_delta {
                                            transcript.push_str(&t);
                                        }
                                    }
                                    if let Some((call_id, name, args)) = ev.tool_call {
                                        if paused.load(Ordering::Relaxed) || muted.load(Ordering::Relaxed) {
                                            let msgs = openai_realtime::tool_output_messages(&call_id, "Paused or muted by user.");
                                            for m in msgs {
                                                let _ = ws.send(Message::Text(m.to_string().into())).await;
                                            }
                                            continue;
                                        }
                                        let app_t = app.clone();
                                        let tx_t = tool_tx.clone();
                                        let id_t = call_id.clone();
                                        let name_t = name.clone();
                                        let args_t = args.clone();
                                        tokio::task::spawn_blocking(move || {
                                            let t0 = Instant::now();
                                            let (result, _) = if name_t == "delegate_pc_task" {
                                                let goal = args_t["goal"].as_str().unwrap_or("").trim().to_string();
                                                let mut brain = super::brain::Brain::default();
                                                let txt = brain
                                                    .respond_with_role(&app_t, &goal, super::router::RouteRole::Control)
                                                    .map(|r| if !r.text.is_empty() { r.text } else { r.error.unwrap_or_else(|| "Task completed.".into()) })
                                                    .unwrap_or_else(|| "Delegated task finished.".into());
                                                (txt, true)
                                            } else {
                                                super::run_tool(&app_t, &name_t, &args_t)
                                            };
                                            let _ = tx_t.send(ToolOutcome {
                                                id: id_t,
                                                name: name_t,
                                                result,
                                                post_frame: None,
                                                elapsed_ms: t0.elapsed().as_millis(),
                                            });
                                        });
                                    }
                                }
                            }
                            if !is_silenced {
                                let phase = if audio_out.is_playing() { "speaking" } else { "listening" };
                                let heard_now = user_transcript.trim();
                                let reply_now = transcript.trim();
                                if !heard_now.is_empty() || !reply_now.is_empty() || audio_out.is_playing() {
                                    super::show(
                                        &app,
                                        Some(live_view(
                                            phase,
                                            if heard_now.is_empty() {
                                                crate::i18n::t("Listening…")
                                            } else {
                                                tail_chars(heard_now, 140)
                                            },
                                            tail_chars(reply_now, 220),
                                            false,
                                            false,
                                            include_visual,
                                        )),
                                    );
                                }
                            }
                        }
                        Some(Ok(Message::Close(frame))) => {
                            let reason = frame
                                .map(|f| format!("{} {}", f.code, f.reason))
                                .unwrap_or_else(|| "closed by server".into());
                            crate::log::line(format!("voice live closed: {reason}"));
                            if transcript.trim().is_empty() {
                                super::show(
                                    &app,
                                    Some(live_view(
                                        "speaking",
                                        crate::i18n::t("Live session"),
                                        format!("Live closed: {reason}"),
                                        false,
                                        false,
                                        include_visual,
                                    )),
                                );
                                tokio::time::sleep(Duration::from_secs(4)).await;
                            }
                            break;
                        }
                        None => break,
                        Some(Err(err)) => {
                            fail_live(&app, format!("Live WebSocket error: {err}"));
                            break;
                        }
                        _ => {}
                    }
                }
                _ = guard_tick.tick() => {
                    if last_activity.elapsed() >= IDLE_DISCONNECT_SECS {
                        crate::log::line("voice live: 120s idle guard triggered, disconnecting");
                        break;
                    }
                    if !is_silenced {
                        // Only double-Esc hard-pauses Live; normal mouse/keyboard browsing keeps
                        // listening & screen context ON and uses soft input yield inside tool_action.
                        if let Some(why) = crate::desktop_control::guard::check_double_esc_abort() {
                            crate::log::line(format!("voice live: emergency pause ({why})"));
                            let _ = super::voice_session_pause(app.clone());
                            continue;
                        }
                        if screen_share_pref
                            && include_visual
                            && driver == LiveDriverKind::GeminiLive
                            && last_screen.elapsed() >= Duration::from_secs(3)
                        {
                            last_screen = Instant::now();
                            if let Ok(Some((mime, img_b64))) =
                                tokio::task::spawn_blocking(crate::desktop_control::capture_realtime_jpeg_base64).await
                            {
                                let digest = frame_digest(&img_b64);
                                if last_screen_digest != Some(digest) {
                                    last_screen_digest = Some(digest);
                                    let frame = gemini::image_frame_message(&img_b64, mime);
                                    let _ = ws.send(Message::Text(frame.to_string().into())).await;
                                }
                            }
                        }
                    }
                }
            }
        }
        let _ = ws.close(None).await;
        capture.stop();
        audio_out.clear();
        let _ = app.emit("live-session-ended", ());
    });

    pill::update(&app, |s| s.voice = None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_modern_wire_and_language_codes() {
        let g = gemini::setup_message(
            "gemini-2.5-flash-native-audio-preview-09-2025",
            "sys",
            &[json!({
                "name": "test",
                "parameters": { "type": "object", "additionalProperties": false }
            })],
            "en_hi",
        );
        assert_eq!(g["setup"]["model"], "models/gemini-2.5-flash-native-audio-preview-09-2025");
        assert_eq!(g["setup"]["inputAudioTranscription"]["languageCodes"], json!(["en-IN", "hi-IN"]));
        assert!(g["setup"]["tools"][0]["functionDeclarations"][0]["parameters"]
            .get("additionalProperties")
            .is_none());

        assert_eq!(gemini::language_codes_for_pref("hi"), vec!["hi-IN"]);
        assert_eq!(gemini::language_codes_for_pref("en"), vec!["en-US"]);
        assert!(gemini::language_codes_for_pref("auto").is_empty());

        let audio = gemini::audio_chunk_message("AQID");
        assert_eq!(audio["realtimeInput"]["audio"]["mimeType"], "audio/pcm;rate=16000");
        assert_eq!(gemini::audio_stream_end_message()["realtimeInput"]["audioStreamEnd"], true);
        assert_eq!(openai_realtime::input_audio_buffer_clear_message()["type"], "input_audio_buffer.clear");

        let ev = gemini::parse_server_message(&json!({
            "goAway": {},
            "toolCallCancellation": { "ids": ["t1"] },
            "serverContent": {
                "interrupted": true,
                "inputTranscription": { "text": "open chrome" },
                "outputTranscription": { "text": "should be suppressed" },
                "modelTurn": { "parts": [{ "inlineData": { "mimeType": "audio/pcm;rate=24000", "data": "AQID" } }] }
            }
        }));
        assert!(ev.rotate);
        assert!(ev.interrupted);
        assert_eq!(ev.cancelled_tool_ids, vec!["t1"]);
        assert_eq!(ev.input_transcript, vec!["open chrome"]);
        assert!(ev.output_transcript.is_empty());
        assert!(ev.audio_b64.is_empty());
        assert_eq!(tail_chars("मिनर्वा नमस्ते", 6), "नमस्ते");

        let o = openai_realtime::session_update_message("sys", &[]);
        assert_eq!(o["type"], "session.update");
        assert_eq!(o["session"]["input_audio_format"], "pcm16");

        let up = openai_realtime::resample_16k_to_24k_pcm16(&[0.0, 0.5, 1.0, 0.0]);
        assert_eq!(up.len(), 6 * 2);
        assert_eq!(base64_decode("AQID"), vec![1, 2, 3]);
    }
}

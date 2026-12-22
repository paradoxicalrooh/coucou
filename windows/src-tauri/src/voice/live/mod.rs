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
use std::sync::{mpsc, Arc};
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

fn live_tools(include_desktop_visual: bool) -> Vec<Value> {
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
    ];
    if include_desktop_visual {
        tools.push(json!({
            "name": "desktop_ui_tree",
            "description": "Read active window UI controls and coordinates.",
            "parameters": { "type": "object", "properties": {} }
        }));
        tools.push(json!({
            "name": "desktop_inspect",
            "description": "Inspect the active window controls and capture a fresh screenshot before acting or verifying.",
            "parameters": { "type": "object", "properties": {} }
        }));
        tools.push(json!({
            "name": "desktop_action",
            "description": "Perform a guarded mouse/keyboard action on desktop. Prefer normalized point {x,y} in [0,1] from top-left (0,0) to bottom-right (1,1).",
            "parameters": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["click", "double_click", "right_click", "drag", "type", "hotkey", "scroll", "focus"] },
                    "point": {
                        "type": "object",
                        "properties": {
                            "x": { "type": "number" },
                            "y": { "type": "number" }
                        },
                        "required": ["x", "y"]
                    },
                    "to": {
                        "type": "object",
                        "properties": {
                            "x": { "type": "number" },
                            "y": { "type": "number" }
                        },
                        "required": ["x", "y"]
                    },
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "text": { "type": "string" },
                    "keys": { "type": "array", "items": { "type": "string" } },
                    "delta": { "type": "integer" },
                    "target_label": { "type": "string" }
                },
                "required": ["kind"]
            }
        }));
    }
    tools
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

    let (tx, rx) = mpsc::channel::<Vec<f32>>();
    let capture = audio::Capture::start(
        audio::Source::Mic(if mic.is_empty() { None } else { Some(mic) }),
        move |s| {
            let _ = tx.send(s.to_vec());
        },
    );
    let mut capture = match capture {
        Ok(c) => c,
        Err(err) => {
            fail_live(&app, format!("Microphone error: {err}"));
            return;
        }
    };
    let audio_out = match audio_out::AudioOut::open() {
        Ok(a) => a,
        Err(err) => {
            capture.stop();
            fail_live(&app, format!("Speaker error: {err}"));
            return;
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

        let tools = live_tools(include_visual);
        let assistant = super::brain::assistant_name(&app);
        let lang_hint = match stt_language.trim().to_ascii_lowercase().as_str() {
            "hi" => "The user speaks Hindi. Ignore background noise and unrelated scripts.",
            "en_in" | "en" => "The user speaks English. Ignore background noise and unrelated scripts.",
            "auto" => "Answer in the language the user speaks. Ignore room noise.",
            _ => "The user speaks English and Hindi (Hinglish). Treat room noise or unrelated scripts as silence.",
        };
        let mode_hint = if include_visual {
            "Computer control is ENABLED. Use normalized point {x,y} in [0,1] for clicks and call desktop_inspect to verify screen changes before retrying."
        } else {
            "Computer control is DISABLED (Chat-only mode). You cannot see or click on the screen; politely tell the user to turn on Computer & MCP if they ask you to control apps."
        };
        let sys_prompt = format!(
            "You are {assistant}, a helpful voice assistant. {lang_hint} {mode_hint} Keep spoken answers concise and natural."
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
                                        "voice live: setupComplete received ({model}, lang={stt_language}, echo_gate={echo_gate_on})"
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
                    fail_live(&app, msg);
                    return;
                }
                Err(_) => {
                    crate::log::line(format!("voice live: setupComplete timeout ({model}), proceeding"));
                }
            }
        }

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
        let mut stream_ended_sent = false;
        let mut echo_gate = echo::EchoGate::default();
        let mut meter = audio::BandMeter::default();
        let mut cancelled_ids = HashSet::<String>::new();

        while !stop.load(Ordering::Relaxed) {
            if last_activity.elapsed() >= IDLE_DISCONNECT_SECS {
                crate::log::line("voice live: 120s idle guard triggered, disconnecting");
                break;
            }

            let is_paused = paused.load(Ordering::Relaxed);
            let is_muted = muted.load(Ordering::Relaxed);

            // Auto-pause on physical mouse takeover (> 36 px after an action) or double-Esc.
            if !is_paused {
                if let Some(why) = crate::desktop_control::guard::check_physical_takeover() {
                    crate::log::line(format!("voice live: auto-paused ({why})"));
                    let _ = super::voice_session_pause(app.clone());
                    continue;
                }
            }

            // Drain available mic chunks continuously so WASAPI buffers never overrun.
            let mut merged = Vec::new();
            while let Ok(c) = rx.try_recv() {
                merged.extend_from_slice(&c);
            }

            if is_paused || is_muted {
                if !stream_ended_sent && driver == LiveDriverKind::GeminiLive {
                    stream_ended_sent = true;
                    let _ = ws
                        .send(Message::Text(gemini::audio_stream_end_message().to_string().into()))
                        .await;
                    let _ = app.emit_to(pill::LABEL, "pill-bands", [0.0f32; 9]);
                    if crate::desktop::is_on_desktop(&app) {
                        let _ = app.emit_to(crate::desktop::LABEL, "pill-bands", [0.0f32; 9]);
                    }
                }
            } else if !merged.is_empty() {
                stream_ended_sent = false;
                let allow_upload = !echo_gate_on || echo_gate.allow_mic_f32(&merged);
                if allow_upload {
                    if meter.feed(&merged) {
                        let _ = app.emit_to(pill::LABEL, "pill-bands", meter.levels);
                        if crate::desktop::is_on_desktop(&app) {
                            let _ = app.emit_to(crate::desktop::LABEL, "pill-bands", meter.levels);
                        }
                    }
                    let rms = (merged.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>()
                        / merged.len() as f64)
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
                            let pcm = pcm16_le_bytes(&merged);
                            let b64 = crate::claude::base64_for(&pcm);
                            gemini::audio_chunk_message(&b64)
                        }
                        LiveDriverKind::OpenAiRealtime | LiveDriverKind::CustomWs => {
                            let pcm = openai_realtime::resample_16k_to_24k_pcm16(&merged);
                            let b64 = crate::claude::base64_for(&pcm);
                            openai_realtime::audio_append_message(&b64)
                        }
                    };
                    if ws.send(Message::Text(msg.to_string().into())).await.is_err() {
                        break;
                    }
                }
            }

            // Optional dirty-gated screen sharing (only while active & unpaused)
            if !is_paused
                && screen_share_pref
                && include_visual
                && driver == LiveDriverKind::GeminiLive
                && last_screen.elapsed() >= Duration::from_secs(3)
            {
                last_screen = Instant::now();
                if let Ok(Some(png_b64)) =
                    tokio::task::spawn_blocking(crate::desktop_control::capture_png_base64).await
                {
                    let digest = frame_digest(&png_b64);
                    if last_screen_digest != Some(digest) {
                        last_screen_digest = Some(digest);
                        let frame = gemini::image_frame_message(&png_b64, "image/png");
                        let _ = ws.send(Message::Text(frame.to_string().into())).await;
                    }
                }
            }

            tokio::select! {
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
                                    if !ev.input_transcript.is_empty() && !is_paused {
                                        if turn_finished {
                                            user_transcript.clear();
                                            transcript.clear();
                                            turn_finished = false;
                                        }
                                        for t in ev.input_transcript {
                                            user_transcript.push_str(&t);
                                        }
                                        hearing_badge_shown = true;
                                    }
                                    if !ev.output_transcript.is_empty()
                                        || !ev.text_chunks.is_empty()
                                        || !ev.audio_b64.is_empty()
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
                                    if !is_paused {
                                        for b64 in ev.audio_b64 {
                                            let bytes = base64_decode(&b64);
                                            echo_gate.speaker_pcm16_24k(&bytes);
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
                                        if paused.load(Ordering::Relaxed)
                                            && matches!(name.as_str(), "desktop_action" | "desktop_inspect" | "desktop_ui_tree")
                                        {
                                            let reply = gemini::tool_response_message(&id, &name, "Paused by user.");
                                            let _ = ws.send(Message::Text(reply.to_string().into())).await;
                                            continue;
                                        }
                                        crate::log::line(format!("voice live tool: {name}"));
                                        let action_label = match name.as_str() {
                                            "open_app" => format!(
                                                "Opening {}…",
                                                args["name"].as_str().unwrap_or("app")
                                            ),
                                            "desktop_inspect" | "desktop_ui_tree" => {
                                                "Checking screen…".to_string()
                                            }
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
                                        let res = if name == "desktop_inspect" {
                                            let (meta, img_opt, _) =
                                                crate::desktop_control::tool_screenshot_with_image(&app);
                                            if let Some(b64) = img_opt {
                                                let frame = gemini::image_frame_message(&b64, "image/png");
                                                let _ = ws.send(Message::Text(frame.to_string().into())).await;
                                            }
                                            meta
                                        } else {
                                            let (r, _) = super::run_tool(&app, &name, &args);
                                            r
                                        };
                                        let reply = gemini::tool_response_message(&id, &name, &res);
                                        let _ = ws.send(Message::Text(reply.to_string().into())).await;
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
                                    if !is_paused {
                                        if let Some(b64) = ev.audio_b64 {
                                            let bytes = base64_decode(&b64);
                                            echo_gate.speaker_pcm16_24k(&bytes);
                                            audio_out.push_pcm16_24k(&bytes);
                                        }
                                        if let Some(t) = ev.text_delta {
                                            transcript.push_str(&t);
                                        }
                                    }
                                    if let Some((call_id, name, args)) = ev.tool_call {
                                        if paused.load(Ordering::Relaxed)
                                            && matches!(name.as_str(), "desktop_action" | "desktop_inspect" | "desktop_ui_tree")
                                        {
                                            let msgs = openai_realtime::tool_output_messages(&call_id, "Paused by user.");
                                            for m in msgs {
                                                let _ = ws.send(Message::Text(m.to_string().into())).await;
                                            }
                                            continue;
                                        }
                                        let (res, _) = super::run_tool(&app, &name, &args);
                                        let msgs = openai_realtime::tool_output_messages(&call_id, &res);
                                        for m in msgs {
                                            let _ = ws.send(Message::Text(m.to_string().into())).await;
                                        }
                                    }
                                }
                            }
                            if !is_paused {
                                let phase = if audio_out.is_playing() { "speaking" } else { "listening" };
                                let heard_now = user_transcript.trim();
                                let reply_now = transcript.trim();
                                if !heard_now.is_empty() || !reply_now.is_empty() || audio_out.is_playing() {
                                    super::show(
                                        &app,
                                        Some(live_view(
                                            phase,
                                            if heard_now.is_empty() {
                                                if is_muted {
                                                    crate::i18n::t("Mic muted")
                                                } else {
                                                    crate::i18n::t("Listening…")
                                                }
                                            } else {
                                                tail_chars(heard_now, 140)
                                            },
                                            tail_chars(reply_now, 220),
                                            false,
                                            is_muted,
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
                _ = tokio::time::sleep(Duration::from_millis(25)) => {}
            }
        }
        let _ = ws.close(None).await;
        audio_out.clear();
        let _ = app.emit("live-session-ended", ());
    });

    capture.stop();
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

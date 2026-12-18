//! Provider-agnostic Bidirectional Live Audio engine:
//! supports Google Gemini Live (`BidiGenerateContent`), OpenAI Realtime (`v1/realtime`),
//! and custom OpenAI-Realtime-compatible WebSocket endpoints.
//!
//! Privacy & Cost Guardrails:
//! - Never started automatically as always-on wake listening; active ONLY via toggle/hotkey.
//! - Auto-disconnects after 120 seconds of idle silence (`IDLE_DISCONNECT_SECS`).
//! - Screen context sharing (`live_screen_share`) is strictly opt-in AND blocked on text-only models.

pub mod audio_out;
pub mod gemini;
pub mod openai_realtime;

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
            "name": "desktop_action",
            "description": "Perform guarded mouse/keyboard action on desktop.",
            "parameters": {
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
    tools
}

fn fail_live(app: &AppHandle, msg: String) {
    crate::log::line(format!("voice live: {msg}"));
    super::show(
        app,
        Some(super::VoiceView {
            phase: "speaking".into(),
            heard: crate::i18n::t("Live session"),
            answer: msg,
        }),
    );
    std::thread::sleep(Duration::from_secs(4));
    pill::update(app, |s| s.voice = None);
}

pub fn run(app: AppHandle, stop: Arc<AtomicBool>) {
    let (driver, model, custom_url, mic, screen_share_pref) = crate::flow::get(&app)
        .map(|f| {
            let p = &f.store.lock().unwrap().prefs;
            (
                LiveDriverKind::parse(&p.live_driver),
                p.live_model.clone(),
                p.live_custom_url.clone(),
                p.mic.clone(),
                p.live_screen_share,
            )
        })
        .unwrap_or((
            LiveDriverKind::GeminiLive,
            "gemini-2.5-flash-native-audio-preview".into(),
            String::new(),
            String::new(),
            false,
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
    let is_multimodal = openai_compat::is_multimodal_model(provider_hint, &model);
    let include_visual = desktop_enabled && is_multimodal;

    let (ws_url, bearer_opt): (String, Option<String>) = match driver {
        LiveDriverKind::GeminiLive => {
            let Some(key) = secrets::get("live-api-key").or_else(|| secrets::get("google-api-key")) else {
                fail_live(&app, crate::i18n::t("Missing Google / Live API key in Voice & Live settings."));
                return;
            };
            (gemini::endpoint_url(&key), None)
        }
        LiveDriverKind::OpenAiRealtime => {
            let Some(key) = secrets::get("live-api-key").or_else(|| secrets::get("openai-api-key")) else {
                fail_live(&app, crate::i18n::t("Missing OpenAI / Live API key in Voice & Live settings."));
                return;
            };
            (openai_realtime::endpoint_url("", &model), Some(key))
        }
        LiveDriverKind::CustomWs => {
            let url = custom_url.trim().to_string();
            if url.is_empty() {
                fail_live(&app, crate::i18n::t("Missing Custom Realtime WebSocket URL."));
                return;
            }
            let key = secrets::get("live-api-key").or_else(|| secrets::get("openai-compatible-key"));
            (url, key)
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
        Some(super::VoiceView {
            phase: "listening".into(),
            heard: crate::i18n::t("Live session connected"),
            answer: String::new(),
        }),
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
        let port = parsed_url.port_or_known_default().unwrap_or(if tls { 443 } else { 80 });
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
        let ws = match tokio_tungstenite::client_async(req, io).await {
            Ok((ws, _)) => ws,
            Err(err) => {
                fail_live(&app, format!("Live WebSocket upgrade failed: {err}"));
                return;
            }
        };
        let mut ws = ws;

        let tools = live_tools(include_visual);
        let assistant = super::brain::assistant_name(&app);
        let sys_prompt = format!(
            "You are {assistant}, a helpful voice assistant. Answer in the language the user speaks (including Hindi if spoken). Keep spoken answers concise and natural."
        );
        let setup_json = match driver {
            LiveDriverKind::GeminiLive => gemini::setup_message(&model, &sys_prompt, &tools),
            LiveDriverKind::OpenAiRealtime | LiveDriverKind::CustomWs => {
                openai_realtime::session_update_message(&sys_prompt, &tools)
            }
        };
        if ws.send(Message::Text(setup_json.to_string().into())).await.is_err() {
            return;
        }

        let mut last_activity = Instant::now();
        let mut last_screen = Instant::now().checked_sub(Duration::from_secs(5)).unwrap_or_else(Instant::now);
        let mut transcript = String::new();

        while !stop.load(Ordering::Relaxed) {
            if last_activity.elapsed() >= IDLE_DISCONNECT_SECS {
                crate::log::line("voice live: 120s idle guard triggered, disconnecting");
                break;
            }

            // Drain available mic chunks and uplink in ~60 ms frames
            let mut merged = Vec::new();
            while let Ok(c) = rx.try_recv() {
                merged.extend_from_slice(&c);
            }
            if !merged.is_empty() {
                let rms = (merged.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>()
                    / merged.len() as f64)
                    .sqrt();
                if rms > 0.008 {
                    last_activity = Instant::now();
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

            // Optional throttled screen sharing (only if explicitly enabled AND multimodal)
            if screen_share_pref
                && is_multimodal
                && driver == LiveDriverKind::GeminiLive
                && last_screen.elapsed() >= Duration::from_secs(2)
            {
                last_screen = Instant::now();
                if let Some(png_b64) = crate::desktop_control::capture_png_base64() {
                    let frame = gemini::image_frame_message(&png_b64, "image/png");
                    let _ = ws.send(Message::Text(frame.to_string().into())).await;
                }
            }

            tokio::select! {
                incoming = ws.next() => {
                    match incoming {
                        Some(Ok(Message::Text(txt))) => {
                            let Ok(v) = serde_json::from_str::<Value>(txt.as_str()) else { continue };
                            last_activity = Instant::now();
                            match driver {
                                LiveDriverKind::GeminiLive => {
                                    let ev = gemini::parse_server_message(&v);
                                    if ev.interrupted {
                                        audio_out.clear();
                                    }
                                    for b64 in ev.audio_b64 {
                                        let bytes = base64_decode(&b64);
                                        audio_out.push_pcm16_24k(&bytes);
                                    }
                                    for t in ev.text_chunks {
                                        transcript.push_str(&t);
                                    }
                                    for (id, name, args) in ev.tool_calls {
                                        let (res, _) = super::run_tool(&app, &name, &args);
                                        let reply = gemini::tool_response_message(&id, &name, &res);
                                        let _ = ws.send(Message::Text(reply.to_string().into())).await;
                                    }
                                }
                                LiveDriverKind::OpenAiRealtime | LiveDriverKind::CustomWs => {
                                    let ev = openai_realtime::parse_server_message(&v);
                                    if ev.interrupted {
                                        audio_out.clear();
                                    }
                                    if let Some(b64) = ev.audio_b64 {
                                        let bytes = base64_decode(&b64);
                                        audio_out.push_pcm16_24k(&bytes);
                                    }
                                    if let Some(t) = ev.text_delta {
                                        transcript.push_str(&t);
                                    }
                                    if let Some((call_id, name, args)) = ev.tool_call {
                                        let (res, _) = super::run_tool(&app, &name, &args);
                                        let msgs = openai_realtime::tool_output_messages(&call_id, &res);
                                        for m in msgs {
                                            let _ = ws.send(Message::Text(m.to_string().into())).await;
                                        }
                                    }
                                }
                            }
                            let phase = if audio_out.is_playing() { "speaking" } else { "listening" };
                            let trimmed = transcript.trim();
                            if !trimmed.is_empty() || audio_out.is_playing() {
                                let preview = if trimmed.len() > 220 {
                                    trimmed[trimmed.len() - 220..].to_string()
                                } else {
                                    trimmed.to_string()
                                };
                                super::show(&app, Some(super::VoiceView {
                                    phase: phase.into(),
                                    heard: crate::i18n::t("Live session"),
                                    answer: preview,
                                }));
                            }
                        }
                        Some(Ok(Message::Close(frame))) => {
                            let reason = frame
                                .map(|f| format!("{} {}", f.code, f.reason))
                                .unwrap_or_else(|| "closed by server".into());
                            crate::log::line(format!("voice live closed: {reason}"));
                            if transcript.trim().is_empty() {
                                super::show(&app, Some(super::VoiceView {
                                    phase: "speaking".into(),
                                    heard: crate::i18n::t("Live session"),
                                    answer: format!("Live closed: {reason}"),
                                }));
                                tokio::time::sleep(Duration::from_secs(4)).await;
                            }
                            break;
                        }
                        None => break,
                        Some(Err(err)) => {
                            crate::log::line(format!("voice live ws error: {err}"));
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
    fn gemini_and_openai_messages_round_trip() {
        let g = gemini::setup_message("gemini-2.5-flash-native-audio-preview", "sys", &[]);
        assert_eq!(g["setup"]["model"], "models/gemini-2.5-flash-native-audio-preview");
        let ev = gemini::parse_server_message(&json!({
            "serverContent": {
                "interrupted": true,
                "modelTurn": { "parts": [{ "inlineData": { "mimeType": "audio/pcm;rate=24000", "data": "AQID" } }] }
            }
        }));
        assert!(ev.interrupted);
        assert_eq!(ev.audio_b64, vec!["AQID"]);

        let o = openai_realtime::session_update_message("sys", &[]);
        assert_eq!(o["type"], "session.update");
        assert_eq!(o["session"]["input_audio_format"], "pcm16");

        let up = openai_realtime::resample_16k_to_24k_pcm16(&[0.0, 0.5, 1.0, 0.0]);
        assert_eq!(up.len(), 6 * 2);
        assert_eq!(base64_decode("AQID"), vec![1, 2, 3]);
    }
}

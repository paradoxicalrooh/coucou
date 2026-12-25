//! OpenAI Realtime & Custom OpenAI-Realtime-compatible WebSocket framing & parser.

use serde_json::{json, Value};

pub fn endpoint_url(custom_url: &str, model: &str) -> String {
    let trimmed = custom_url.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    let m = if model.trim().is_empty() {
        "gpt-4o-realtime-preview"
    } else {
        model.trim()
    };
    format!("wss://api.openai.com/v1/realtime?model={m}")
}

pub fn session_update_message(system_prompt: &str, tool_decls: &[Value]) -> Value {
    let tools: Vec<Value> = tool_decls
        .iter()
        .map(|d| {
            json!({
                "type": "function",
                "name": d["name"],
                "description": d["description"],
                "parameters": d.get("parameters").or_else(|| d.get("input_schema")).cloned().unwrap_or_else(|| json!({"type":"object"})),
            })
        })
        .collect();
    json!({
        "type": "session.update",
        "session": {
            "modalities": ["text", "audio"],
            "instructions": system_prompt,
            "voice": "alloy",
            "input_audio_format": "pcm16",
            "output_audio_format": "pcm16",
            "turn_detection": {
                "type": "server_vad",
                "threshold": 0.5,
                "prefix_padding_ms": 300,
                "silence_duration_ms": 500
            },
            "tools": tools,
            "tool_choice": "auto"
        }
    })
}

pub fn audio_append_message(pcm16_24k_b64: &str) -> Value {
    json!({
        "type": "input_audio_buffer.append",
        "audio": pcm16_24k_b64
    })
}

pub fn input_audio_buffer_clear_message() -> Value {
    json!({
        "type": "input_audio_buffer.clear"
    })
}

pub fn tool_output_messages(call_id: &str, result: &str) -> [Value; 2] {
    [
        json!({
            "type": "conversation.item.create",
            "item": {
                "type": "function_call_output",
                "call_id": call_id,
                "output": result
            }
        }),
        json!({ "type": "response.create" }),
    ]
}

/// Linearly upsamples 16 kHz mono f32 input to 24 kHz mono little-endian PCM16 bytes.
pub fn resample_16k_to_24k_pcm16(samples_16k: &[f32]) -> Vec<u8> {
    if samples_16k.is_empty() {
        return Vec::new();
    }
    let out_len = (samples_16k.len() * 3) / 2;
    let mut out = Vec::with_capacity(out_len * 2);
    for i in 0..out_len {
        let pos = (i as f64) * (2.0 / 3.0);
        let idx = (pos.floor() as usize).min(samples_16k.len() - 1);
        let next = (idx + 1).min(samples_16k.len() - 1);
        let frac = (pos - idx as f64) as f32;
        let sample = samples_16k[idx] * (1.0 - frac) + samples_16k[next] * frac;
        let q = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
    out
}

#[derive(Debug, Default)]
pub struct ParsedRealtimeEvent {
    pub interrupted: bool,
    pub audio_b64: Option<String>,
    pub text_delta: Option<String>,
    pub tool_call: Option<(String, String, Value)>,
}

pub fn parse_server_message(v: &Value) -> ParsedRealtimeEvent {
    let mut out = ParsedRealtimeEvent::default();
    match v.get("type").and_then(Value::as_str).unwrap_or("") {
        "input_audio_buffer.speech_started" => out.interrupted = true,
        "response.audio.delta" => {
            out.audio_b64 = v.get("delta").and_then(Value::as_str).map(String::from);
        }
        "response.audio_transcript.delta" | "response.text.delta" => {
            out.text_delta = v.get("delta").and_then(Value::as_str).map(String::from);
        }
        "response.function_call_arguments.done" => {
            let call_id = v.get("call_id").and_then(Value::as_str).unwrap_or("").to_string();
            let name = v.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            let args_str = v.get("arguments").and_then(Value::as_str).unwrap_or("{}");
            let args: Value = serde_json::from_str(args_str).unwrap_or_else(|_| json!({}));
            if !name.is_empty() {
                out.tool_call = Some((call_id, name, args));
            }
        }
        _ => {}
    }
    out
}

//! Google Gemini Live (`BidiGenerateContent`) protocol framing & parser,
//! aligned with DeskDive (`src/models/brain/gemini_live.rs`).

use serde_json::{json, Value};

/// Header-authenticated WebSocket endpoint (key is sent via `x-goog-api-key` header,
/// never exposed inside the URL query string).
pub fn endpoint_url() -> &'static str {
    "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
}

/// Maps Coucou's `stt_language` preference to BCP-47 `languageCodes` for Gemini Live
/// `inputAudioTranscription`, preventing random foreign-script hallucinations on noise.
pub fn language_codes_for_pref(pref: &str) -> Vec<&'static str> {
    match pref.trim().to_ascii_lowercase().as_str() {
        "hi" | "hi-in" | "hindi" => vec!["hi-IN"],
        "en_in" | "en-in" => vec!["en-IN"],
        "en" | "en-us" | "english" => vec!["en-US"],
        "auto" | "unrestricted" => vec![],
        // Default ("en_hi" or empty): bias strictly to English (India) + Hindi (India).
        _ => vec!["en-IN", "hi-IN"],
    }
}

/// Recursively removes `additionalProperties` from JSON schemas because Gemini Live
/// rejects function declarations that include it.
pub fn strip_additional_properties(v: &mut Value) {
    match v {
        Value::Object(map) => {
            map.remove("additionalProperties");
            for child in map.values_mut() {
                strip_additional_properties(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_additional_properties(item);
            }
        }
        _ => {}
    }
}

pub fn setup_message(
    model: &str,
    system_prompt: &str,
    tool_decls: &[Value],
    lang_pref: &str,
) -> Value {
    let model_name = if model.trim().is_empty() {
        "models/gemini-2.5-flash-native-audio-preview-09-2025".to_string()
    } else if model.starts_with("models/") {
        model.trim().to_string()
    } else {
        format!("models/{}", model.trim())
    };
    let codes = language_codes_for_pref(lang_pref);
    let input_tx = if codes.is_empty() {
        json!({})
    } else {
        json!({ "languageCodes": codes })
    };
    let mut setup = json!({
        "model": model_name,
        "generationConfig": {
            "responseModalities": ["AUDIO"],
        },
        "systemInstruction": {
            "parts": [{ "text": system_prompt }]
        },
        "inputAudioTranscription": input_tx,
        "outputAudioTranscription": {},
    });
    if !tool_decls.is_empty() {
        let mut cleaned = tool_decls.to_vec();
        for decl in &mut cleaned {
            strip_additional_properties(decl);
        }
        setup["tools"] = json!([{ "functionDeclarations": cleaned }]);
    }
    json!({ "setup": setup })
}

/// Modern `realtimeInput.audio` frame (16 kHz mono PCM16 LE).
pub fn audio_chunk_message(pcm16_16k_b64: &str) -> Value {
    json!({
        "realtimeInput": {
            "audio": {
                "mimeType": "audio/pcm;rate=16000",
                "data": pcm16_16k_b64
            }
        }
    })
}

/// Signals end-of-audio-stream when pausing or muting the microphone.
pub fn audio_stream_end_message() -> Value {
    json!({
        "realtimeInput": {
            "audioStreamEnd": true
        }
    })
}

/// Modern `realtimeInput.video` frame (compact JPEG preferred).
pub fn image_frame_message(image_b64: &str, mime: &str) -> Value {
    json!({
        "realtimeInput": {
            "video": {
                "mimeType": mime,
                "data": image_b64
            }
        }
    })
}

pub fn tool_response_message(call_id: &str, name: &str, result: &str) -> Value {
    json!({
        "toolResponse": {
            "functionResponses": [{
                "id": call_id,
                "name": name,
                "response": { "result": result }
            }]
        }
    })
}

/// Modern `realtimeInput.text` message (used for trailing wake-word commands).
pub fn client_text_message(text: &str) -> Value {
    json!({
        "realtimeInput": {
            "text": text
        }
    })
}

#[derive(Debug, Default)]
pub struct ParsedGeminiEvent {
    pub interrupted: bool,
    pub rotate: bool,
    pub turn_complete: bool,
    pub audio_b64: Vec<String>,
    pub text_chunks: Vec<String>,
    pub input_transcript: Vec<String>,
    pub output_transcript: Vec<String>,
    pub tool_calls: Vec<(String, String, Value)>,
    pub cancelled_tool_ids: Vec<String>,
}

pub fn parse_server_message(v: &Value) -> ParsedGeminiEvent {
    let mut out = ParsedGeminiEvent::default();
    if v.get("goAway").is_some() {
        out.rotate = true;
    }
    if let Some(ids) = v.pointer("/toolCallCancellation/ids").and_then(Value::as_array) {
        for id in ids {
            if let Some(s) = id.as_str() {
                out.cancelled_tool_ids.push(s.to_string());
            }
        }
    }
    if let Some(sc) = v.get("serverContent") {
        let interrupted = sc.get("interrupted").and_then(Value::as_bool) == Some(true);
        out.interrupted = interrupted;
        if let Some(t) = sc.pointer("/inputTranscription/text").and_then(Value::as_str) {
            if !t.is_empty() {
                out.input_transcript.push(t.to_string());
            }
        }
        // Suppress stale model output chunks when the server marks the turn interrupted.
        if !interrupted {
            if let Some(t) = sc.pointer("/outputTranscription/text").and_then(Value::as_str) {
                if !t.is_empty() {
                    out.output_transcript.push(t.to_string());
                }
            }
            if let Some(parts) = sc.pointer("/modelTurn/parts").and_then(Value::as_array) {
                for part in parts {
                    if let Some(t) = part.get("text").and_then(Value::as_str) {
                        if !t.is_empty() {
                            out.text_chunks.push(t.to_string());
                        }
                    }
                    if let Some(inline) = part.get("inlineData") {
                        let mime = inline.get("mimeType").and_then(Value::as_str).unwrap_or("");
                        if mime.starts_with("audio/pcm") {
                            if let Some(d) = inline.get("data").and_then(Value::as_str) {
                                out.audio_b64.push(d.to_string());
                            }
                        }
                    }
                }
            }
        }
        if sc.get("turnComplete").and_then(Value::as_bool) == Some(true) {
            out.turn_complete = true;
        }
    }
    if let Some(calls) = v.pointer("/toolCall/functionCalls").and_then(Value::as_array) {
        for call in calls {
            let id = call.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            let name = call.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
            if !name.is_empty() {
                out.tool_calls.push((id, name, args));
            }
        }
    }
    out
}

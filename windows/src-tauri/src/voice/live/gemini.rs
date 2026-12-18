//! Google Gemini Live (`BidiGenerateContent`) protocol framing & parser.

use serde_json::{json, Value};

pub fn endpoint_url(api_key: &str) -> String {
    format!(
        "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent?key={}",
        api_key.trim()
    )
}

pub fn setup_message(model: &str, system_prompt: &str, tool_decls: &[Value]) -> Value {
    let model_name = if model.trim().is_empty() {
        "models/gemini-2.5-flash-native-audio-preview".to_string()
    } else if model.starts_with("models/") {
        model.trim().to_string()
    } else {
        format!("models/{}", model.trim())
    };
    let mut setup = json!({
        "model": model_name,
        "generationConfig": {
            "responseModalities": ["AUDIO"],
        },
        "systemInstruction": {
            "parts": [{ "text": system_prompt }]
        },
    });
    if !tool_decls.is_empty() {
        setup["tools"] = json!([{ "functionDeclarations": tool_decls }]);
    }
    json!({ "setup": setup })
}

pub fn audio_chunk_message(pcm16_16k_b64: &str) -> Value {
    json!({
        "realtimeInput": {
            "mediaChunks": [{
                "mimeType": "audio/pcm;rate=16000",
                "data": pcm16_16k_b64
            }]
        }
    })
}

pub fn image_frame_message(png_or_jpeg_b64: &str, mime: &str) -> Value {
    json!({
        "realtimeInput": {
            "mediaChunks": [{
                "mimeType": mime,
                "data": png_or_jpeg_b64
            }]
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

#[derive(Debug, Default)]
pub struct ParsedGeminiEvent {
    pub interrupted: bool,
    pub audio_b64: Vec<String>,
    pub text_chunks: Vec<String>,
    pub tool_calls: Vec<(String, String, Value)>,
}

pub fn parse_server_message(v: &Value) -> ParsedGeminiEvent {
    let mut out = ParsedGeminiEvent::default();
    if let Some(sc) = v.get("serverContent") {
        if sc.get("interrupted").and_then(Value::as_bool) == Some(true) {
            out.interrupted = true;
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

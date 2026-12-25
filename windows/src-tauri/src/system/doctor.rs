//! DeskDive-style **on-demand** 1-Click System & AI Doctor.
//! Runs ONLY when the user clicks "Run Check" — zero background polling.

use cpal::traits::HostTrait;
use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::{speech, voice, Shared};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorCheck {
    pub id: String,
    pub status: String, // "ok" | "warn" | "fail"
    pub title: String,
    pub detail: String,
    pub fix_page: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorReport {
    pub checks: Vec<DoctorCheck>,
    pub ok_count: usize,
    pub warn_count: usize,
    pub fail_count: usize,
}

#[tauri::command]
pub async fn system_doctor(app: AppHandle) -> DoctorReport {
    tauri::async_runtime::spawn_blocking(move || run_checks(&app))
        .await
        .unwrap_or_else(|e| DoctorReport {
            checks: vec![DoctorCheck {
                id: "internal".into(),
                status: "fail".into(),
                title: "Doctor error".into(),
                detail: e.to_string(),
                fix_page: None,
            }],
            ok_count: 0,
            warn_count: 0,
            fail_count: 1,
        })
}

fn run_checks(app: &AppHandle) -> DoctorReport {
    let mut checks = Vec::new();

    // 1. Microphone & Speaker
    let host = cpal::default_host();
    let has_mic = host.default_input_device().is_some();
    checks.push(DoctorCheck {
        id: "mic".into(),
        status: if has_mic { "ok" } else { "fail" }.into(),
        title: "Microphone".into(),
        detail: if has_mic {
            "Default input device detected.".into()
        } else {
            "No microphone input device found.".into()
        },
        fix_page: (!has_mic).then(|| "speech".into()),
    });

    let has_spk = host.default_output_device().is_some();
    checks.push(DoctorCheck {
        id: "speaker".into(),
        status: if has_spk { "ok" } else { "warn" }.into(),
        title: "Speaker output".into(),
        detail: if has_spk {
            "Default audio output device detected.".into()
        } else {
            "No output device detected for voice playback.".into()
        },
        fix_page: (!has_spk).then(|| "voice".into()),
    });

    // 2. Speech-to-Text
    let stt_ready = speech::is_ready();
    let stt_local = speech::is_local_backend();
    checks.push(DoctorCheck {
        id: "stt".into(),
        status: if stt_ready { "ok" } else { "warn" }.into(),
        title: "Speech-to-Text".into(),
        detail: if stt_ready {
            if stt_local {
                "Local offline STT model is ready.".into()
            } else {
                "Cloud STT API key is configured.".into()
            }
        } else {
            "Download Parakeet/Whisper or add a Cloud STT key.".into()
        },
        fix_page: Some("speech".into()),
    });

    // 3. Voice ID
    let vid_model = speech::speaker_id::model_present();
    let vid_enrolled = speech::speaker_id::is_enrolled();
    let vid_enabled = crate::flow::get(app)
        .is_some_and(|f| f.store.lock().unwrap().prefs.voice_id_enabled);
    checks.push(DoctorCheck {
        id: "voice_id".into(),
        status: if vid_enrolled && vid_enabled {
            "ok"
        } else {
            "warn"
        }
        .into(),
        title: "Voice ID".into(),
        detail: if vid_enrolled && vid_enabled {
            "Trained and filtering out background voices.".into()
        } else if vid_model {
            "Model ready — train 3 samples to lock wake word to your voice.".into()
        } else {
            "Optional: download 28 MB CAM++ model and train 3 samples.".into()
        },
        fix_page: Some("voiceId".into()),
    });

    // 4. Shared / Active AI Model
    let settings = app
        .try_state::<Shared>()
        .map(|s| s.settings.lock().unwrap().clone())
        .unwrap_or_default();
    let route = voice::router::resolve_route(&settings, "");
    let has_brain = voice::has_any_brain(app);
    checks.push(DoctorCheck {
        id: "model".into(),
        status: if !has_brain {
            "fail"
        } else if route.limited_text_only {
            "warn"
        } else {
            "ok"
        }
        .into(),
        title: "Active AI model".into(),
        detail: if !has_brain {
            "No AI key or local server connected.".into()
        } else {
            let mode = if route.is_multimodal {
                "Multimodal (vision + control)"
            } else {
                "Text-only (no screenshot capture)"
            };
            format!("{} / {} · {mode}", route.provider_id, route.model)
        },
        fix_page: Some("chat".into()),
    });

    // 5. Live transport (only flagged if selected)
    let is_live = crate::flow::get(app)
        .is_some_and(|f| f.store.lock().unwrap().prefs.voice_transport == "live");
    if is_live {
        let live_ok = voice::live::is_ready(app);
        checks.push(DoctorCheck {
            id: "live".into(),
            status: if live_ok { "ok" } else { "fail" }.into(),
            title: "Bidirectional Live".into(),
            detail: if live_ok {
                "Live API key or endpoint is configured.".into()
            } else {
                "Add a Google, OpenAI, or Live API key for Live mode.".into()
            },
            fix_page: Some("voice".into()),
        });
    }

    // 6. Desktop Control & Elevation boundary
    let elevated = crate::desktop_control::guard::is_foreground_elevated();
    let dc_on = settings.desktop_control.enabled;
    checks.push(DoctorCheck {
        id: "desktop_control".into(),
        status: if !dc_on {
            "warn"
        } else if elevated {
            "warn"
        } else {
            "ok"
        }
        .into(),
        title: "Computer & MCP control".into(),
        detail: if !dc_on {
            "Disabled (Chat-only mode). Enable in Computer & MCP to control apps.".into()
        } else if elevated {
            "Foreground window is elevated (Admin/UAC) — Windows blocks input there.".into()
        } else {
            format!("Enabled ({} mode, calm={}).", settings.desktop_control.mode, settings.desktop_control.calm_pacing)
        },
        fix_page: Some("control".into()),
    });

    // 7. FFmpeg (optional screen recording)
    let has_ffmpeg = crate::platform::find_on_path("ffmpeg").is_some()
        || (!settings.capture.ffmpeg_path.trim().is_empty()
            && std::path::Path::new(settings.capture.ffmpeg_path.trim()).exists());
    checks.push(DoctorCheck {
        id: "ffmpeg".into(),
        status: if has_ffmpeg { "ok" } else { "warn" }.into(),
        title: "FFmpeg (screen recording)".into(),
        detail: if has_ffmpeg {
            "Available for video capture.".into()
        } else {
            "Optional: install FFmpeg for screen recording.".into()
        },
        fix_page: (!has_ffmpeg).then(|| "capture".into()),
    });

    let ok_count = checks.iter().filter(|c| c.status == "ok").count();
    let warn_count = checks.iter().filter(|c| c.status == "warn").count();
    let fail_count = checks.iter().filter(|c| c.status == "fail").count();
    DoctorReport {
        checks,
        ok_count,
        warn_count,
        fail_count,
    }
}

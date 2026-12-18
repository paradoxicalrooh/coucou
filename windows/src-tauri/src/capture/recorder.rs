//! Screen + system audio / microphone recorder powered by `ffmpeg.exe`
//! (`CREATE_NO_WINDOW`) writing MP4 into the Coucou Captures folder and tracking
//! the active recording inside the 30-day capture history.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State as TauriState};

use super::screenshot::{captures_folder, record_capture_item, CaptureItem};
use crate::platform::{self, no_console};
use crate::settings::CaptureSettings;
use crate::Shared;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecorderStatus {
    pub recording: bool,
    pub elapsed_seconds: u32,
    pub ffmpeg_found: bool,
    pub output_path: Option<String>,
    pub error: Option<String>,
}

struct ActiveRec {
    child: Child,
    output_path: PathBuf,
    file_name: String,
    started_at: i64,
    retention_days: u32,
}

static REC: LazyLock<Mutex<Option<ActiveRec>>> = LazyLock::new(|| Mutex::new(None));

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn find_ffmpeg(cfg: &CaptureSettings) -> Option<PathBuf> {
    let custom = cfg.ffmpeg_path.trim();
    if !custom.is_empty() {
        let p = PathBuf::from(custom);
        if p.exists() {
            return Some(p);
        }
    }
    for cand in platform::cli_candidates("ffmpeg") {
        if cand.exists() {
            return Some(cand);
        }
    }
    #[cfg(target_os = "windows")]
    {
        let mut cmd = Command::new("where.exe");
        no_console(&mut cmd);
        if let Ok(out) = cmd.arg("ffmpeg.exe").output() {
            if out.status.success() {
                if let Some(first) = String::from_utf8_lossy(&out.stdout).lines().next() {
                    let p = PathBuf::from(first.trim());
                    if p.exists() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

fn current_status(cfg: &CaptureSettings) -> RecorderStatus {
    let mut guard = REC.lock().unwrap();
    if let Some(active) = guard.as_mut() {
        if let Ok(Some(_)) = active.child.try_wait() {
            *guard = None;
        } else {
            let elapsed = (now_secs() - active.started_at).max(0) as u32;
            return RecorderStatus {
                recording: true,
                elapsed_seconds: elapsed,
                ffmpeg_found: true,
                output_path: Some(active.output_path.to_string_lossy().to_string()),
                error: None,
            };
        }
    }
    RecorderStatus {
        recording: false,
        elapsed_seconds: 0,
        ffmpeg_found: find_ffmpeg(cfg).is_some(),
        output_path: None,
        error: None,
    }
}

#[tauri::command]
pub fn capture_recorder_status(state: TauriState<'_, Shared>) -> RecorderStatus {
    let cfg = state.settings.lock().unwrap().capture.clone();
    current_status(&cfg)
}

#[tauri::command]
pub fn capture_record_start(
    app: AppHandle,
    state: TauriState<'_, Shared>,
    with_system_audio: Option<bool>,
    with_mic: Option<bool>,
) -> Result<RecorderStatus, String> {
    let cfg = state.settings.lock().unwrap().capture.clone();
    let Some(ffmpeg) = find_ffmpeg(&cfg) else {
        return Err("ffmpeg.exe not found. Install FFmpeg or set its path in Settings → Capture.".into());
    };
    {
        let mut g = REC.lock().unwrap();
        if g.is_some() {
            return Ok(current_status(&cfg));
        }
        let dir = captures_folder(&cfg);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let t = platform::local_time();
        let file_name = format!(
            "Recording {:04}-{:02}-{:02} {:02}.{:02}.{:02}.mp4",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        );
        let output_path = dir.join(&file_name);

        let mut cmd = Command::new(&ffmpeg);
        no_console(&mut cmd);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(target_os = "windows")]
        {
            cmd.args(["-y", "-f", "gdigrab", "-framerate", "30", "-i", "desktop"]);
            let sys_audio = with_system_audio.unwrap_or(cfg.record_system_audio);
            let mic = with_mic.unwrap_or(cfg.record_mic);
            if sys_audio {
                cmd.args(["-f", "dshow", "-i", "audio=virtual-audio-capturer"]);
            } else if mic {
                cmd.args(["-f", "dshow", "-i", "audio=Microphone"]);
            }
            cmd.args(["-vcodec", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"]);
            if sys_audio || mic {
                cmd.args(["-acodec", "aac", "-shortest"]);
            }
            cmd.arg(&output_path);
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (with_system_audio, with_mic);
            return Err("Screen recording is currently implemented on Windows.".into());
        }

        let child = cmd.spawn().map_err(|e| format!("Failed to start FFmpeg: {e}"))?;
        let started_at = now_secs();
        *g = Some(ActiveRec {
            child,
            output_path: output_path.clone(),
            file_name,
            started_at,
            retention_days: cfg.retention_days,
        });
    }

    let app_tick = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            interval.tick().await;
            let status = {
                let mut guard = REC.lock().unwrap();
                let Some(active) = guard.as_mut() else {
                    break;
                };
                if let Ok(Some(_)) = active.child.try_wait() {
                    *guard = None;
                    break;
                }
                RecorderStatus {
                    recording: true,
                    elapsed_seconds: (now_secs() - active.started_at).max(0) as u32,
                    ffmpeg_found: true,
                    output_path: Some(active.output_path.to_string_lossy().to_string()),
                    error: None,
                }
            };
            let _ = app_tick.emit("recorder-status", &status);
        }
        let _ = app_tick.emit(
            "recorder-status",
            RecorderStatus {
                recording: false,
                elapsed_seconds: 0,
                ffmpeg_found: true,
                output_path: None,
                error: None,
            },
        );
    });

    Ok(current_status(&cfg))
}

#[tauri::command]
pub async fn capture_record_stop(app: AppHandle) -> Result<Option<CaptureItem>, String> {
    let active = REC.lock().unwrap().take();
    let Some(mut rec) = active else {
        return Ok(None);
    };
    let item = tokio::task::spawn_blocking(move || {
        if let Some(mut stdin) = rec.child.stdin.take() {
            let _ = stdin.write_all(b"q\n");
            let _ = stdin.flush();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            match rec.child.try_wait() {
                Ok(Some(_)) => break,
                _ if std::time::Instant::now() >= deadline => {
                    let _ = rec.child.kill();
                    let _ = rec.child.wait();
                    break;
                }
                _ => std::thread::sleep(Duration::from_millis(80)),
            }
        }
        if !rec.output_path.exists() {
            return None;
        }
        let size_bytes = fs::metadata(&rec.output_path).map(|m| m.len()).unwrap_or(0);
        let item = CaptureItem {
            id: format!("rec-{}", rec.started_at),
            kind: "recording".into(),
            file_name: rec.file_name,
            path: rec.output_path.to_string_lossy().to_string(),
            width: 0,
            height: 0,
            size_bytes,
            created_at: rec.started_at,
        };
        record_capture_item(item.clone(), rec.retention_days);
        Some(item)
    })
    .await
    .map_err(|e| e.to_string())?;

    if let Some(it) = &item {
        let _ = app.emit("capture-ready", it);
    }
    Ok(item)
}

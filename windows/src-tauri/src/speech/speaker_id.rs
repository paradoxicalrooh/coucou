//! Local offline Voice ID (speaker verification) using `sherpa-onnx`
//! `SpeakerEmbeddingExtractor` and the CAM++ ONNX model already pinned in
//! `speech::DIARIZER` (`embedding.onnx`, ~28.2 MB, SHA-256 verified).
//!
//! Resource discipline:
//! - Lazy-loads `SpeakerEmbeddingExtractor` ONLY when Voice ID is enabled & enrolled
//!   (or during active training/testing).
//! - Uses `num_threads: 1` for minimal memory footprint and low CPU burst.
//! - Auto-unloads inside `speech::unload()` whenever voice idles.
//! - Keeps ONLY the numerical L2-normalized embedding vector on disk (`Flow/voice_id.json`),
//!   never raw voice recordings.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sherpa_onnx::{SpeakerEmbeddingExtractor, SpeakerEmbeddingExtractorConfig};
use tauri::{AppHandle, Emitter};

use super::audio;
use super::SAMPLE_RATE;

const EMBEDDING_FILE: &str = "embedding.onnx";

fn embedding_spec() -> &'static super::ModelFile {
    super::DIARIZER
        .files
        .iter()
        .find(|f| f.name == EMBEDDING_FILE)
        .expect("embedding.onnx pinned in speech::DIARIZER")
}

pub const SAMPLES_NEEDED: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceIdProfile {
    pub name: String,
    pub samples_count: usize,
    pub dim: usize,
    pub embedding: Vec<f32>,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceIdStatus {
    pub model_present: bool,
    pub model_downloading: bool,
    pub download_progress: f64,
    pub download_error: Option<String>,
    pub enrolled: bool,
    pub samples_count: usize,
    pub pending_samples: usize,
    pub updated_at: Option<u64>,
    pub enabled: bool,
    pub threshold: f32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceIdSampleResult {
    pub ok: bool,
    pub sample_index: usize,
    pub total_needed: usize,
    pub enrolled: bool,
    pub quality: f32,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceIdTestResult {
    pub ok: bool,
    pub score: f32,
    pub threshold: f32,
    pub matched: bool,
    pub error: Option<String>,
}

static EXTRACTOR: OnceLock<Mutex<Option<Arc<SpeakerEmbeddingExtractor>>>> = OnceLock::new();
static PROFILE: OnceLock<Mutex<Option<Option<VoiceIdProfile>>>> = OnceLock::new();
static ENROLL_BUFFER: OnceLock<Mutex<Vec<Vec<f32>>>> = OnceLock::new();
static DOWNLOADING: AtomicBool = AtomicBool::new(false);
static DL_PROGRESS: OnceLock<Mutex<f64>> = OnceLock::new();
static DL_ERROR: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn extractor_slot() -> &'static Mutex<Option<Arc<SpeakerEmbeddingExtractor>>> {
    EXTRACTOR.get_or_init(|| Mutex::new(None))
}

fn profile_slot() -> &'static Mutex<Option<Option<VoiceIdProfile>>> {
    PROFILE.get_or_init(|| Mutex::new(None))
}

fn enroll_buf() -> &'static Mutex<Vec<Vec<f32>>> {
    ENROLL_BUFFER.get_or_init(|| Mutex::new(Vec::new()))
}

fn dl_progress_slot() -> &'static Mutex<f64> {
    DL_PROGRESS.get_or_init(|| Mutex::new(0.0))
}

fn dl_error_slot() -> &'static Mutex<Option<String>> {
    DL_ERROR.get_or_init(|| Mutex::new(None))
}

pub fn embedding_path() -> PathBuf {
    super::DIARIZER.dir().join(EMBEDDING_FILE)
}

pub fn model_present() -> bool {
    std::fs::metadata(embedding_path())
        .map(|m| m.len() == embedding_spec().size)
        .unwrap_or(false)
}

fn profile_path() -> PathBuf {
    crate::platform::local_dir().join("Flow").join("voice_id.json")
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ── Pure vector math (unit-tested) ────────────────────────────────────────────

pub fn l2_normalize(v: &[f32]) -> Vec<f32> {
    let norm = v.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>().sqrt();
    if norm <= 1e-12 {
        return vec![0.0; v.len()];
    }
    v.iter().map(|&x| (x as f64 / norm) as f32).collect()
}

pub fn average_embeddings(samples: &[Vec<f32>]) -> Option<Vec<f32>> {
    let first = samples.first()?;
    let dim = first.len();
    if dim == 0 || samples.iter().any(|s| s.len() != dim) {
        return None;
    }
    let mut acc = vec![0.0f64; dim];
    for s in samples {
        let norm = l2_normalize(s);
        for (i, &val) in norm.iter().enumerate() {
            acc[i] += val as f64;
        }
    }
    let avg: Vec<f32> = acc.into_iter().map(|x| (x / samples.len() as f64) as f32).collect();
    Some(l2_normalize(&avg))
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        let fx = x as f64;
        let fy = y as f64;
        dot += fx * fy;
        na += fx * fx;
        nb += fy * fy;
    }
    let denom = (na * nb).sqrt();
    if denom <= 1e-12 {
        return 0.0;
    }
    (dot / denom).clamp(-1.0, 1.0) as f32
}

fn rms_energy(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

// ── Profile persistence ───────────────────────────────────────────────────────

fn load_profile() -> Option<VoiceIdProfile> {
    let mut slot = profile_slot().lock().unwrap();
    if let Some(cached) = slot.as_ref() {
        return cached.clone();
    }
    let loaded = std::fs::read_to_string(profile_path())
        .ok()
        .and_then(|s| serde_json::from_str::<VoiceIdProfile>(&s).ok())
        .filter(|p| !p.embedding.is_empty() && p.embedding.len() == p.dim);
    *slot = Some(loaded.clone());
    loaded
}

fn save_profile(profile: &VoiceIdProfile) -> Result<(), String> {
    let path = profile_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string(profile).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    *profile_slot().lock().unwrap() = Some(Some(profile.clone()));
    Ok(())
}

pub fn is_enrolled() -> bool {
    load_profile().is_some()
}

// ── Lazy ONNX extractor (frees RAM on speech::unload) ─────────────────────────

fn get_extractor() -> Option<Arc<SpeakerEmbeddingExtractor>> {
    if !model_present() {
        return None;
    }
    if let Some(ext) = extractor_slot().lock().unwrap().as_ref() {
        return Some(ext.clone());
    }
    let config = SpeakerEmbeddingExtractorConfig {
        model: Some(embedding_path().to_string_lossy().to_string()),
        num_threads: 1,
        debug: false,
        provider: Some("cpu".to_string()),
    };
    let ext = SpeakerEmbeddingExtractor::create(&config).map(Arc::new);
    if let Some(ref e) = ext {
        crate::log::line(format!("voice_id: CAM++ loaded (dim={})", e.dim()));
        *extractor_slot().lock().unwrap() = Some(e.clone());
    }
    ext
}

/// Frees the CAM++ ONNX session from RAM.
pub fn unload() {
    let was_loaded = extractor_slot().lock().unwrap().take().is_some();
    if was_loaded {
        crate::log::line("voice_id: CAM++ unloaded");
    }
}

fn extract_embedding(samples: &[f32]) -> Result<Vec<f32>, String> {
    if samples.len() < (SAMPLE_RATE as usize) / 2 {
        return Err("Audio sample is too short.".into());
    }
    let ext = get_extractor().ok_or_else(|| "Voice ID model is not downloaded yet.".to_string())?;
    let stream = ext
        .create_stream()
        .ok_or_else(|| "Failed to create speaker embedding stream.".to_string())?;
    stream.accept_waveform(SAMPLE_RATE as i32, samples);
    stream.input_finished();
    if !ext.is_ready(&stream) {
        return Err("Speak clearly for at least 2 seconds.".into());
    }
    let emb = ext
        .compute(&stream)
        .ok_or_else(|| "Could not compute voiceprint embedding.".to_string())?;
    Ok(l2_normalize(&emb))
}

/// Fast verification helper called directly by `voice/mod.rs`.
/// Returns `None` if Voice ID is unavailable or not enrolled (allowing voice through).
pub fn verify_audio(samples: &[f32], threshold: f32) -> Option<(bool, f32)> {
    let profile = load_profile()?;
    let emb = extract_embedding(samples).ok()?;
    let score = cosine_similarity(&profile.embedding, &emb);
    Some((score >= threshold.clamp(0.25, 0.85), score))
}

// ── Mic recording helper for Training / Testing ───────────────────────────────

fn record_mic_seconds(mic_name: &str, secs: f32) -> Result<Vec<f32>, String> {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<f32>>();
    let mic = if mic_name.trim().is_empty() {
        None
    } else {
        Some(mic_name.trim().to_string())
    };
    let mut cap = audio::Capture::start(audio::Source::Mic(mic), move |s| {
        let _ = tx.send(s.to_vec());
    })?;
    let target_len = (SAMPLE_RATE as f32 * secs) as usize;
    let deadline = Instant::now() + Duration::from_secs_f32(secs + 1.0);
    let mut buf = Vec::with_capacity(target_len);
    while buf.len() < target_len && Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(chunk) => buf.extend_from_slice(&chunk),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    cap.stop();
    if buf.len() > target_len {
        buf.truncate(target_len);
    }
    Ok(buf)
}

// ── Model downloader (reuses exact pinned CAM++ SHA-256) ──────────────────────

async fn download_embedding_impl(app: &AppHandle) -> Result<(), String> {
    let spec = embedding_spec();
    let dir = super::DIARIZER.dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dest = dir.join(spec.name);
    if std::fs::metadata(&dest).map(|m| m.len() == spec.size).unwrap_or(false) {
        return Ok(());
    }
    let part = dir.join(format!("{}.part", spec.name));
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .user_agent(concat!("Coucou/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let mut resp = client.get(spec.url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut got: u64 = 0;
    let mut last_emit = Instant::now();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        out.write_all(&chunk).map_err(|e| e.to_string())?;
        hash.update(&chunk);
        got += chunk.len() as u64;
        if got > spec.size {
            break;
        }
        if last_emit.elapsed() > Duration::from_millis(200) {
            last_emit = Instant::now();
            *dl_progress_slot().lock().unwrap() = got as f64 / spec.size as f64;
            let _ = app.emit("voice-id-status", build_status(app));
        }
    }
    out.flush().map_err(|e| e.to_string())?;
    drop(out);
    let hex: String = hash.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect();
    if got != spec.size || hex != spec.sha256 {
        let _ = std::fs::remove_file(&part);
        return Err("Downloaded Voice ID model failed checksum verification.".into());
    }
    std::fs::rename(&part, &dest).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn build_status(app: &AppHandle) -> VoiceIdStatus {
    let profile = load_profile();
    let (enabled, threshold) = crate::flow::get(app)
        .map(|f| {
            let p = &f.store.lock().unwrap().prefs;
            (p.voice_id_enabled, p.voice_id_threshold)
        })
        .unwrap_or((false, 0.50));
    VoiceIdStatus {
        model_present: model_present(),
        model_downloading: DOWNLOADING.load(Ordering::Relaxed),
        download_progress: *dl_progress_slot().lock().unwrap(),
        download_error: dl_error_slot().lock().unwrap().clone(),
        enrolled: profile.is_some(),
        samples_count: profile.as_ref().map(|p| p.samples_count).unwrap_or(0),
        pending_samples: enroll_buf().lock().unwrap().len(),
        updated_at: profile.as_ref().map(|p| p.updated_at),
        enabled,
        threshold,
    }
}

// ── Tauri commands ────────────────────────────────────────────────────────────

#[tauri::command]
pub fn voice_id_status(app: AppHandle) -> VoiceIdStatus {
    build_status(&app)
}

#[tauri::command]
pub fn voice_id_download_model(app: AppHandle) {
    if DOWNLOADING.swap(true, Ordering::AcqRel) {
        return;
    }
    *dl_progress_slot().lock().unwrap() = 0.0;
    *dl_error_slot().lock().unwrap() = None;
    let _ = app.emit("voice-id-status", build_status(&app));
    tauri::async_runtime::spawn(async move {
        let res = download_embedding_impl(&app).await;
        DOWNLOADING.store(false, Ordering::Release);
        match res {
            Ok(()) => {
                *dl_progress_slot().lock().unwrap() = 1.0;
                crate::log::line("voice_id: CAM++ model ready");
            }
            Err(e) => {
                crate::log::line(format!("voice_id: model download failed: {e}"));
                *dl_error_slot().lock().unwrap() = Some(e);
            }
        }
        let _ = app.emit("voice-id-status", build_status(&app));
    });
}

#[tauri::command]
pub async fn voice_id_record_sample(app: AppHandle, mic_name: Option<String>) -> VoiceIdSampleResult {
    let mic = mic_name
        .unwrap_or_default()
        .trim()
        .to_string();
    let app_clone = app.clone();
    let res = tauri::async_runtime::spawn_blocking(move || -> VoiceIdSampleResult {
        if !model_present() {
            return VoiceIdSampleResult {
                ok: false,
                sample_index: enroll_buf().lock().unwrap().len(),
                total_needed: SAMPLES_NEEDED,
                enrolled: is_enrolled(),
                quality: 0.0,
                error: Some("Download the Voice ID model first.".into()),
            };
        }
        let samples = match record_mic_seconds(&mic, 3.2) {
            Ok(s) => s,
            Err(e) => {
                return VoiceIdSampleResult {
                    ok: false,
                    sample_index: enroll_buf().lock().unwrap().len(),
                    total_needed: SAMPLES_NEEDED,
                    enrolled: is_enrolled(),
                    quality: 0.0,
                    error: Some(format!("Microphone error: {e}")),
                };
            }
        };
        let rms = rms_energy(&samples);
        if rms < 0.008 {
            return VoiceIdSampleResult {
                ok: false,
                sample_index: enroll_buf().lock().unwrap().len(),
                total_needed: SAMPLES_NEEDED,
                enrolled: is_enrolled(),
                quality: rms,
                error: Some("Too quiet — speak normally closer to your microphone.".into()),
            };
        }
        let emb = match extract_embedding(&samples) {
            Ok(e) => e,
            Err(e) => {
                return VoiceIdSampleResult {
                    ok: false,
                    sample_index: enroll_buf().lock().unwrap().len(),
                    total_needed: SAMPLES_NEEDED,
                    enrolled: is_enrolled(),
                    quality: rms,
                    error: Some(e),
                };
            }
        };
        let (count, enrolled) = {
            let mut buf = enroll_buf().lock().unwrap();
            buf.push(emb);
            let n = buf.len();
            if n >= SAMPLES_NEEDED {
                if let Some(avg) = average_embeddings(&buf) {
                    let profile = VoiceIdProfile {
                        name: "Owner".into(),
                        samples_count: n,
                        dim: avg.len(),
                        embedding: avg,
                        updated_at: now_secs(),
                    };
                    if let Err(e) = save_profile(&profile) {
                        return VoiceIdSampleResult {
                            ok: false,
                            sample_index: n,
                            total_needed: SAMPLES_NEEDED,
                            enrolled: false,
                            quality: rms,
                            error: Some(format!("Failed to save Voice ID: {e}")),
                        };
                    }
                    buf.clear();
                    // Auto-enable Voice ID once 3 samples are saved.
                    if let Some(flow) = crate::flow::get(&app_clone) {
                        let mut store = flow.store.lock().unwrap();
                        store.prefs.voice_id_enabled = true;
                        let _ = store.save_prefs();
                    }
                    // Free CAM++ right away if voice isn't actively listening.
                    if !crate::voice::is_listening() {
                        unload();
                    }
                    (SAMPLES_NEEDED, true)
                } else {
                    (n, false)
                }
            } else {
                (n, false)
            }
        };
        VoiceIdSampleResult {
            ok: true,
            sample_index: count,
            total_needed: SAMPLES_NEEDED,
            enrolled,
            quality: (rms * 10.0).clamp(0.0, 1.0),
            error: None,
        }
    })
    .await
    .unwrap_or_else(|e| VoiceIdSampleResult {
        ok: false,
        sample_index: 0,
        total_needed: SAMPLES_NEEDED,
        enrolled: false,
        quality: 0.0,
        error: Some(e.to_string()),
    });
    let _ = app.emit("voice-id-status", build_status(&app));
    res
}

#[tauri::command]
pub async fn voice_id_test_sample(app: AppHandle, mic_name: Option<String>) -> VoiceIdTestResult {
    let mic = mic_name.unwrap_or_default().trim().to_string();
    let threshold = crate::flow::get(&app)
        .map(|f| f.store.lock().unwrap().prefs.voice_id_threshold)
        .unwrap_or(0.50);
    tauri::async_runtime::spawn_blocking(move || {
        let Some(profile) = load_profile() else {
            return VoiceIdTestResult {
                ok: false,
                score: 0.0,
                threshold,
                matched: false,
                error: Some("Train your Voice ID first (3 short samples).".into()),
            };
        };
        let samples = match record_mic_seconds(&mic, 2.5) {
            Ok(s) => s,
            Err(e) => {
                return VoiceIdTestResult {
                    ok: false,
                    score: 0.0,
                    threshold,
                    matched: false,
                    error: Some(format!("Microphone error: {e}")),
                };
            }
        };
        let res = match extract_embedding(&samples) {
            Ok(emb) => {
                let score = cosine_similarity(&profile.embedding, &emb);
                VoiceIdTestResult {
                    ok: true,
                    score,
                    threshold,
                    matched: score >= threshold,
                    error: None,
                }
            }
            Err(e) => VoiceIdTestResult {
                ok: false,
                score: 0.0,
                threshold,
                matched: false,
                error: Some(e),
            },
        };
        if !crate::voice::is_listening() {
            unload();
        }
        res
    })
    .await
    .unwrap_or_else(|e| VoiceIdTestResult {
        ok: false,
        score: 0.0,
        threshold,
        matched: false,
        error: Some(e.to_string()),
    })
}

#[tauri::command]
pub fn voice_id_reset(app: AppHandle) -> VoiceIdStatus {
    enroll_buf().lock().unwrap().clear();
    *profile_slot().lock().unwrap() = Some(None);
    let _ = std::fs::remove_file(profile_path());
    if let Some(flow) = crate::flow::get(&app) {
        let mut store = flow.store.lock().unwrap();
        store.prefs.voice_id_enabled = false;
        let _ = store.save_prefs();
    }
    unload();
    let st = build_status(&app);
    let _ = app.emit("voice-id-status", &st);
    st
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_id_math_normalizes_averages_and_scores() {
        let a = l2_normalize(&[3.0, 4.0]);
        assert!((a[0] - 0.6).abs() < 1e-5);
        assert!((a[1] - 0.8).abs() < 1e-5);

        let avg = average_embeddings(&[vec![1.0, 0.0], vec![0.0, 1.0]]).unwrap();
        assert!((cosine_similarity(&avg, &[1.0, 1.0]) - 1.0).abs() < 1e-5);

        assert!(cosine_similarity(&[1.0, 0.0], &[1.0, 0.0]) > 0.99);
        assert!(cosine_similarity(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-5);
        assert!(cosine_similarity(&[1.0], &[1.0, 0.0]).abs() < 1e-5);
        assert!(average_embeddings(&[vec![1.0], vec![1.0, 2.0]]).is_none());
    }

    #[test]
    fn embedding_spec_uses_valid_sha256_from_diarizer() {
        let spec = embedding_spec();
        assert_eq!(spec.name, "embedding.onnx");
        assert_eq!(spec.size, 28_281_164);
        assert_eq!(spec.sha256.len(), 64, "SHA-256 hex digest must be 64 chars");
        assert!(spec.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}

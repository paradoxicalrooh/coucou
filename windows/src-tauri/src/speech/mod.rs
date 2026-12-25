// Speech to text on this computer: NVIDIA's Parakeet (25 languages) through
// sherpa-onnx, and the small models that tell the voices of a call apart. The
// Mac runs the same Parakeet through FluidAudio (ParakeetEngine.swift).
//
// Nothing is downloaded until the user clicks Download in Coucou → Settings.
// The files come from Hugging Face at a pinned revision, are checked against
// their SHA-256 and kept in %LOCALAPPDATA%\Coucou\Models (Windows) or
// ~/.local/share/coucou/Models (Linux). From then on everything runs offline.

pub mod audio;
pub mod kws;
pub mod speaker_id;

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use sherpa_onnx::{
    OfflineRecognizer, OfflineRecognizerConfig, OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig,
    OfflineTransducerModelConfig, OfflineWhisperModelConfig,
};
use tauri::{AppHandle, Emitter};

use crate::notes::builder::{TimedWord, Turn};

/// Every model works on 16 kHz mono.
pub const SAMPLE_RATE: u32 = 16_000;

struct ModelFile {
    name: &'static str,
    url: &'static str,
    size: u64,
    sha256: &'static str,
}

/// A set of files downloaded together.
pub struct ModelSet {
    pub id: &'static str,
    files: &'static [ModelFile],
}

impl ModelSet {
    pub fn dir(&self) -> PathBuf {
        models_dir().join(self.id)
    }

    fn path(&self, name: &str) -> String {
        self.dir().join(name).to_string_lossy().to_string()
    }

    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// Every file is there with its size (the hash was checked when it came in).
    pub fn is_present(&self) -> bool {
        self.files.iter().all(|f| std::fs::metadata(self.dir().join(f.name)).map(|m| m.len() == f.size).unwrap_or(false))
    }
}

/// Parakeet TDT 0.6B v3, int8: the dictation and the calls' words (about 670 MB).
pub static PARAKEET: ModelSet = ModelSet {
    id: "parakeet-tdt-0.6b-v3-int8",
    files: &[
        ModelFile {
            name: "encoder.int8.onnx",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/2bda32ec70b097a55adaa07d9a7173915b43cc78/encoder.int8.onnx",
            size: 652_184_281,
            sha256: "acfc2b4456377e15d04f0243af540b7fe7c992f8d898d751cf134c3a55fd2247",
        },
        ModelFile {
            name: "decoder.int8.onnx",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/2bda32ec70b097a55adaa07d9a7173915b43cc78/decoder.int8.onnx",
            size: 11_845_275,
            sha256: "179e50c43d1a9de79c8a24149a2f9bac6eb5981823f2a2ed88d655b24248db4e",
        },
        ModelFile {
            name: "joiner.int8.onnx",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/2bda32ec70b097a55adaa07d9a7173915b43cc78/joiner.int8.onnx",
            size: 6_355_277,
            sha256: "3164c13fc2821009440d20fcb5fdc78bff28b4db2f8d0f0b329101719c0948b3",
        },
        ModelFile {
            name: "tokens.txt",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/2bda32ec70b097a55adaa07d9a7173915b43cc78/tokens.txt",
            size: 93_939,
            sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
        },
    ],
};

/// pyannote's segmentation and a speaker embedding model: who speaks when, in a
/// call (about 30 MB).
pub static DIARIZER: ModelSet = ModelSet {
    id: "diarizer",
    files: &[
        ModelFile {
            name: "segmentation.int8.onnx",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-pyannote-segmentation-3-0/resolve/9403a6902bb58e3d5ae8c7e77c3422de279db2e0/model.int8.onnx",
            size: 1_540_506,
            sha256: "d582f4b4c6b48205de7e0643c57df0df5615a3c176189be3fc461e9d18827b5d",
        },
        ModelFile {
            name: "embedding.onnx",
            url: "https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/0743f301363dec56491a490f6d6cbc9d67f9a3bf/3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx",
            size: 28_281_164,
            sha256: "aa3cfc16963a10586a9393f5035d6d6b57e98d358b347f80c2a30bf4f00ceba2",
        },
    ],
};

/// Whisper Base int8 ONNX (~160 MB total, 99 languages).
pub static WHISPER_BASE: ModelSet = ModelSet {
    id: "whisper-base",
    files: &[
        ModelFile {
            name: "base-encoder.int8.onnx",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-base/resolve/bb53ee204431c90d314c1cc08d28d23e5b7927cc/base-encoder.int8.onnx",
            size: 29_120_534,
            sha256: "0b8fb1304b6109976038efff5ace81720e00386f3ff6b54ee8c75291ca0a1e11",
        },
        ModelFile {
            name: "base-decoder.int8.onnx",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-base/resolve/bb53ee204431c90d314c1cc08d28d23e5b7927cc/base-decoder.int8.onnx",
            size: 130_672_026,
            sha256: "9759d217388a01b3a4c7c15533201067b48ae819c4daafc8624e64b9409dc02d",
        },
        ModelFile {
            name: "base-tokens.txt",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-base/resolve/bb53ee204431c90d314c1cc08d28d23e5b7927cc/base-tokens.txt",
            size: 816_730,
            sha256: "b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126",
        },
    ],
};

/// Whisper Small int8 ONNX (~375 MB total, higher accuracy).
pub static WHISPER_SMALL: ModelSet = ModelSet {
    id: "whisper-small",
    files: &[
        ModelFile {
            name: "small-encoder.int8.onnx",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-small/resolve/8f3c18b358db4d1f2fc1eae49d75cd20989e4309/small-encoder.int8.onnx",
            size: 112_442_483,
            sha256: "4cbe7b22fa9026b843b60a68640c747de05bafb1a11b57edc0e66c232d9f33a9",
        },
        ModelFile {
            name: "small-decoder.int8.onnx",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-small/resolve/8f3c18b358db4d1f2fc1eae49d75cd20989e4309/small-decoder.int8.onnx",
            size: 262_226_114,
            sha256: "acad50b5c782696e91b55914cc5ab4f756f1532f76e22aa6fc615f39fb69a8ee",
        },
        ModelFile {
            name: "small-tokens.txt",
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-small/resolve/8f3c18b358db4d1f2fc1eae49d75cd20989e4309/small-tokens.txt",
            size: 816_730,
            sha256: "b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126",
        },
    ],
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SttBackend {
    Parakeet,
    WhisperBase,
    WhisperSmall,
    OpenAiApi,
    GroqApi,
    CustomStt,
}

impl SttBackend {
    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "whisper_base" => Self::WhisperBase,
            "whisper_small" => Self::WhisperSmall,
            "openai_api" => Self::OpenAiApi,
            "groq_api" => Self::GroqApi,
            "custom_stt" => Self::CustomStt,
            _ => Self::Parakeet,
        }
    }

    pub fn is_local(self) -> bool {
        matches!(self, Self::Parakeet | Self::WhisperBase | Self::WhisperSmall)
    }
}

struct SttConfig {
    backend: SttBackend,
    cloud_model: String,
    custom_url: String,
    language: String,
}

fn stt_config() -> &'static Mutex<SttConfig> {
    static C: OnceLock<Mutex<SttConfig>> = OnceLock::new();
    C.get_or_init(|| {
        Mutex::new(SttConfig {
            backend: SttBackend::Parakeet,
            cloud_model: "gpt-4o-mini-transcribe".into(),
            custom_url: String::new(),
            language: "auto".into(),
        })
    })
}

pub fn configure_stt(backend: &str, cloud_model: &str, custom_url: &str) {
    let parsed = SttBackend::parse(backend);
    let mut cfg = stt_config().lock().unwrap();
    let changed = cfg.backend != parsed;
    cfg.backend = parsed;
    cfg.cloud_model = cloud_model.trim().to_string();
    cfg.custom_url = custom_url.trim().to_string();
    drop(cfg);
    if changed {
        unload();
    }
}

static WAKE_FORCE_EN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Temporarily pins offline Whisper wake listening to English when the wake
/// phrase is in Latin script, without changing Live conversation languages.
pub fn set_wake_force_english(on: bool) {
    let prev = WAKE_FORCE_EN.swap(on, std::sync::atomic::Ordering::Relaxed);
    if prev != on && active_backend().is_local() && !matches!(active_backend(), SttBackend::Parakeet) {
        unload();
    }
}

pub(crate) fn effective_whisper_lang(configured: &str, force_en: bool) -> String {
    if force_en {
        "en".into()
    } else if configured == "auto" {
        String::new()
    } else {
        configured.to_string()
    }
}

pub fn configure_stt_language(lang: &str) {
    let norm = match lang.trim().to_ascii_lowercase().as_str() {
        "en" | "en_in" | "en-in" | "en-us" | "english" => "en",
        "hi" | "hi-in" | "hindi" => "hi",
        _ => "auto",
    }
    .to_string();
    let mut cfg = stt_config().lock().unwrap();
    let changed = cfg.language != norm;
    cfg.language = norm;
    drop(cfg);
    if changed && active_backend().is_local() && !matches!(active_backend(), SttBackend::Parakeet) {
        unload();
    }
}

pub fn active_backend() -> SttBackend {
    stt_config().lock().unwrap().backend
}

pub fn is_local_backend() -> bool {
    active_backend().is_local()
}

pub fn models_dir() -> PathBuf {
    crate::settings::local_dir().join("Models")
}

// ── Download state ────────────────────────────────────────────────────────────

/// What the Settings page shows about the models.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum ModelState {
    Missing,
    Downloading { fraction: f64 },
    Ready,
    Failed { error: String },
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelsStatus {
    pub kws: ModelState,
    pub parakeet: ModelState,
    pub whisper_base: ModelState,
    pub whisper_small: ModelState,
    pub kws_mb: u64,
    /// Size of the Parakeet + Diarizer download in MB.
    pub download_mb: u64,
    pub whisper_base_mb: u64,
    pub whisper_small_mb: u64,
}

struct Downloads {
    running: Option<String>,
    fraction: f64,
    error: Option<(String, String)>,
}

fn downloads() -> &'static Mutex<Downloads> {
    static D: OnceLock<Mutex<Downloads>> = OnceLock::new();
    D.get_or_init(|| Mutex::new(Downloads { running: None, fraction: 0.0, error: None }))
}

fn state_for(kind: &str, ready: bool, d: &Downloads) -> ModelState {
    if d.running.as_deref() == Some(kind) {
        ModelState::Downloading { fraction: d.fraction }
    } else if ready {
        ModelState::Ready
    } else if let Some((err_kind, err)) = &d.error {
        if err_kind == kind {
            ModelState::Failed { error: err.clone() }
        } else {
            ModelState::Missing
        }
    } else {
        ModelState::Missing
    }
}

/// Model sets status for Settings → Speech & Models.
pub fn status() -> ModelsStatus {
    let d = downloads().lock().unwrap();
    ModelsStatus {
        kws: state_for("kws", kws::is_present(), &d),
        parakeet: state_for("parakeet", PARAKEET.is_present() && DIARIZER.is_present(), &d),
        whisper_base: state_for("whisper_base", WHISPER_BASE.is_present(), &d),
        whisper_small: state_for("whisper_small", WHISPER_SMALL.is_present(), &d),
        kws_mb: kws::ARCHIVE_SIZE / 1_000_000,
        download_mb: (PARAKEET.total_size() + DIARIZER.total_size()) / 1_000_000,
        whisper_base_mb: WHISPER_BASE.total_size() / 1_000_000,
        whisper_small_mb: WHISPER_SMALL.total_size() / 1_000_000,
    }
}

pub fn is_ready() -> bool {
    match active_backend() {
        SttBackend::Parakeet => PARAKEET.is_present(),
        SttBackend::WhisperBase => WHISPER_BASE.is_present(),
        SttBackend::WhisperSmall => WHISPER_SMALL.is_present(),
        SttBackend::OpenAiApi => {
            crate::secrets::present("stt-api-key") || crate::secrets::present("openai-api-key")
        }
        SttBackend::GroqApi => {
            crate::secrets::present("groq-api-key") || crate::secrets::present("stt-api-key")
        }
        SttBackend::CustomStt => {
            let url = stt_config().lock().unwrap().custom_url.clone();
            !url.is_empty() && crate::net::normalise_server_url(&url).is_ok()
        }
    }
}

fn emit_status(app: &AppHandle) {
    let _ = app.emit("speech-models", status());
    crate::voice::sync(app);
}

/// Downloads what is missing for the active/parakeet set.
pub fn download(app: AppHandle) {
    let kind = match active_backend() {
        SttBackend::WhisperBase => "whisper_base",
        SttBackend::WhisperSmall => "whisper_small",
        _ => "parakeet",
    };
    download_kind(app, kind.into());
}

pub fn download_kind(app: AppHandle, kind: String) {
    let kind_norm = match kind.as_str() {
        "kws" => "kws",
        "whisper_base" => "whisper_base",
        "whisper_small" => "whisper_small",
        _ => "parakeet",
    }
    .to_string();
    {
        let mut d = downloads().lock().unwrap();
        if d.running.is_some() {
            return;
        }
        d.running = Some(kind_norm.clone());
        d.fraction = 0.0;
        d.error = None;
    }
    emit_status(&app);
    tauri::async_runtime::spawn(async move {
        let result = if kind_norm == "kws" {
            let app_cb = app.clone();
            kws::download_model(move |frac| {
                downloads().lock().unwrap().fraction = frac;
                emit_status(&app_cb);
            })
            .await
        } else {
            download_sets(&app, &kind_norm).await
        };
        {
            let mut d = downloads().lock().unwrap();
            d.running = None;
            if let Err(err) = &result {
                d.error = Some((kind_norm.clone(), err.clone()));
            }
        }
        match result {
            Ok(()) => {
                crate::log::line(format!("speech models ({kind_norm}) downloaded"));
                if kind_norm != "kws" {
                    preload();
                }
            }
            Err(err) => crate::log::line(format!("speech models ({kind_norm}) download failed: {err}")),
        }
        emit_status(&app);
    });
}

async fn download_sets(app: &AppHandle, kind: &str) -> Result<(), String> {
    let sets: Vec<&'static ModelSet> = match kind {
        "whisper_base" => vec![&WHISPER_BASE],
        "whisper_small" => vec![&WHISPER_SMALL],
        _ => vec![&PARAKEET, &DIARIZER],
    };
    let total: u64 = sets.iter().map(|s| s.total_size()).sum();
    let mut done: u64 = 0;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .user_agent(concat!("Coucou/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let mut last_emit = Instant::now();
    for set in sets {
        let dir = set.dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        for file in set.files {
            let path = dir.join(file.name);
            if std::fs::metadata(&path).map(|m| m.len() == file.size).unwrap_or(false) {
                done += file.size;
                continue;
            }
            let part = dir.join(format!("{}.part", file.name));
            let mut response = client.get(file.url).send().await.map_err(|e| e.to_string())?;
            if !response.status().is_success() {
                return Err(format!("{} — HTTP {}", file.name, response.status().as_u16()));
            }
            let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
            let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
            let mut got: u64 = 0;
            while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
                out.write_all(&chunk).map_err(|e| e.to_string())?;
                hash.update(&chunk);
                got += chunk.len() as u64;
                if got > file.size {
                    break;
                }
                if last_emit.elapsed() > Duration::from_millis(250) {
                    last_emit = Instant::now();
                    downloads().lock().unwrap().fraction = (done + got) as f64 / total as f64;
                    emit_status(app);
                }
            }
            out.flush().map_err(|e| e.to_string())?;
            drop(out);
            let digest = hash.finish();
            let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
            if got != file.size || hex != file.sha256 {
                let _ = std::fs::remove_file(&part);
                return Err(format!("{}: the file that came in is not the expected one", file.name));
            }
            std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
            done += file.size;
        }
    }
    Ok(())
}

/// Deletes models (`parakeet` | `whisper_base` | `whisper_small` | `"all"`).
pub fn remove(app: &AppHandle) {
    remove_kind(app, "all".into());
}

pub fn remove_kind(app: &AppHandle, kind: String) {
    unload();
    match kind.as_str() {
        "kws" => {
            kws::remove_model();
        }
        "parakeet" => {
            let _ = std::fs::remove_dir_all(PARAKEET.dir());
            if speaker_id::is_enrolled() {
                let _ = std::fs::remove_file(DIARIZER.dir().join("segmentation.int8.onnx"));
            } else {
                let _ = std::fs::remove_dir_all(DIARIZER.dir());
            }
        }
        "whisper_base" => {
            let _ = std::fs::remove_dir_all(WHISPER_BASE.dir());
        }
        "whisper_small" => {
            let _ = std::fs::remove_dir_all(WHISPER_SMALL.dir());
        }
        _ => {
            kws::remove_model();
            let _ = std::fs::remove_dir_all(PARAKEET.dir());
            if !speaker_id::is_enrolled() {
                let _ = std::fs::remove_dir_all(DIARIZER.dir());
            }
            let _ = std::fs::remove_dir_all(WHISPER_BASE.dir());
            let _ = std::fs::remove_dir_all(WHISPER_SMALL.dir());
        }
    }
    downloads().lock().unwrap().error = None;
    emit_status(app);
}

// ── Recognition ───────────────────────────────────────────────────────────────

fn recognizer_slot() -> &'static Mutex<Option<(SttBackend, Arc<OfflineRecognizer>)>> {
    static R: OnceLock<Mutex<Option<(SttBackend, Arc<OfflineRecognizer>)>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(None))
}

/// Serialises loading: two callers never load the 650 MB model twice.
fn load_lock() -> &'static Mutex<()> {
    static L: OnceLock<Mutex<()>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(()))
}

static KEEP_IN_MEMORY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static UNLOAD_SECS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(300);
static LAST_USED_SECS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static REAPER_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn touch_used() {
    LAST_USED_SECS.store(now_secs(), std::sync::atomic::Ordering::Relaxed);
}

pub fn configure_memory(keep_in_memory: bool, unload_minutes: u32) {
    use std::sync::atomic::Ordering::Relaxed;
    KEEP_IN_MEMORY.store(keep_in_memory, Relaxed);
    let mins = u64::from(unload_minutes.clamp(1, 120));
    UNLOAD_SECS.store(mins * 60, Relaxed);
    if !keep_in_memory && recognizer_slot().lock().unwrap().is_some() {
        ensure_reaper();
    }
}

fn ensure_reaper() {
    use std::sync::atomic::Ordering::{AcqRel, Relaxed};
    if KEEP_IN_MEMORY.load(Relaxed) || REAPER_RUNNING.swap(true, AcqRel) {
        return;
    }
    std::thread::Builder::new()
        .name("coucou-speech-reaper".into())
        .spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(30));
                if recognizer_slot().lock().unwrap().is_none() {
                    break;
                }
                if KEEP_IN_MEMORY.load(Relaxed)
                    || crate::voice::is_listening()
                    || IN_FLIGHT.load(Relaxed) > 0
                {
                    continue;
                }
                let idle = now_secs().saturating_sub(LAST_USED_SECS.load(Relaxed));
                if idle >= UNLOAD_SECS.load(Relaxed) {
                    unload();
                    crate::log::line(format!("Parakeet unloaded after {idle}s idle"));
                    break;
                }
            }
            REAPER_RUNNING.store(false, Relaxed);
        })
        .ok();
}

fn threads() -> i32 {
    std::thread::available_parallelism().map(|n| n.get().clamp(1, 4) as i32).unwrap_or(2)
}

/// The loaded local recognizer (Parakeet or Whisper), loading on first use.
pub fn recognizer() -> Option<Arc<OfflineRecognizer>> {
    let backend = active_backend();
    if !backend.is_local() {
        return None;
    }
    if let Some((kind, r)) = recognizer_slot().lock().unwrap().as_ref() {
        if *kind == backend {
            return Some(r.clone());
        }
    }
    let ready = match backend {
        SttBackend::Parakeet => PARAKEET.is_present(),
        SttBackend::WhisperBase => WHISPER_BASE.is_present(),
        SttBackend::WhisperSmall => WHISPER_SMALL.is_present(),
        _ => false,
    };
    if !ready {
        return None;
    }
    let _guard = load_lock().lock().unwrap();
    if let Some((kind, r)) = recognizer_slot().lock().unwrap().as_ref() {
        if *kind == backend {
            return Some(r.clone());
        }
    }
    // Drop previously loaded model before allocating the newly selected one.
    *recognizer_slot().lock().unwrap() = None;

    let mut config = OfflineRecognizerConfig::default();
    let label = match backend {
        SttBackend::Parakeet => {
            config.model_config.transducer = OfflineTransducerModelConfig {
                encoder: Some(PARAKEET.path("encoder.int8.onnx")),
                decoder: Some(PARAKEET.path("decoder.int8.onnx")),
                joiner: Some(PARAKEET.path("joiner.int8.onnx")),
            };
            config.model_config.tokens = Some(PARAKEET.path("tokens.txt"));
            config.model_config.model_type = Some("nemo_transducer".into());
            "Parakeet"
        }
        SttBackend::WhisperBase => {
            let lang = stt_config().lock().unwrap().language.clone();
            let force_en = WAKE_FORCE_EN.load(std::sync::atomic::Ordering::Relaxed);
            config.model_config.whisper = OfflineWhisperModelConfig {
                encoder: Some(WHISPER_BASE.path("base-encoder.int8.onnx")),
                decoder: Some(WHISPER_BASE.path("base-decoder.int8.onnx")),
                language: Some(effective_whisper_lang(&lang, force_en)),
                task: Some("transcribe".into()),
                ..Default::default()
            };
            config.model_config.tokens = Some(WHISPER_BASE.path("base-tokens.txt"));
            config.model_config.model_type = Some("whisper".into());
            "Whisper Base"
        }
        SttBackend::WhisperSmall => {
            let lang = stt_config().lock().unwrap().language.clone();
            let force_en = WAKE_FORCE_EN.load(std::sync::atomic::Ordering::Relaxed);
            config.model_config.whisper = OfflineWhisperModelConfig {
                encoder: Some(WHISPER_SMALL.path("small-encoder.int8.onnx")),
                decoder: Some(WHISPER_SMALL.path("small-decoder.int8.onnx")),
                language: Some(effective_whisper_lang(&lang, force_en)),
                task: Some("transcribe".into()),
                ..Default::default()
            };
            config.model_config.tokens = Some(WHISPER_SMALL.path("small-tokens.txt"));
            config.model_config.model_type = Some("whisper".into());
            "Whisper Small"
        }
        _ => return None,
    };
    config.model_config.num_threads = threads();
    let started = Instant::now();
    let r = OfflineRecognizer::create(&config).map(Arc::new);
    match &r {
        Some(_) => crate::log::line(format!("{label} loaded in {:?}", started.elapsed())),
        None => crate::log::line(format!("{label} could not be loaded")),
    }
    *recognizer_slot().lock().unwrap() = r.as_ref().map(|arc| (backend, arc.clone()));
    if r.is_some() {
        touch_used();
        ensure_reaper();
    }
    r
}

/// Loads the active local model in the background when enabled.
pub fn preload() {
    let backend = active_backend();
    if !backend.is_local() {
        return;
    }
    if let Some((kind, _)) = recognizer_slot().lock().unwrap().as_ref() {
        if *kind == backend {
            return;
        }
    }
    std::thread::spawn(|| {
        let _ = recognizer();
    });
}

/// Frees the model's memory (dictation turned off, models removed).
pub fn unload() {
    *recognizer_slot().lock().unwrap() = None;
    speaker_id::unload();
}

/// What was said, and each word with its place in the audio.
#[derive(Debug, Clone, Default)]
pub struct Transcript {
    pub text: String,
    pub words: Vec<TimedWord>,
}

/// Longest stretch given to the model at once. Longer audio is cut where it is
/// quietest, near this length.
const MAX_CHUNK_SECONDS: f64 = 28.0;

/// Silence given to the model before and after each stretch, in samples.
///
/// A dictation starts the moment the key goes down: the microphone opens with
/// a little click and the first word is already under way. Parakeet, which
/// guesses the language by itself, then often starts in English and keeps
/// going ("Okay, that marche plutôt bien. Moi, le truc is that…"). Half a
/// second of silence first, as a call always has, and it hears the language
/// that is spoken (tests: `a_sudden_start_keeps_its_language`).
const LEAD_SILENCE: usize = SAMPLE_RATE as usize / 2;
const TAIL_SILENCE: usize = SAMPLE_RATE as usize * 3 / 10;

/// `chunk` between the silences the model is given it with.
pub fn padded(chunk: &[f32]) -> Vec<f32> {
    let mut out = Vec::with_capacity(LEAD_SILENCE + chunk.len() + TAIL_SILENCE);
    out.resize(LEAD_SILENCE, 0.0);
    out.extend_from_slice(chunk);
    out.resize(out.len() + TAIL_SILENCE, 0.0);
    out
}

/// Encodes 16 kHz mono f32 samples into a standard RIFF WAV byte buffer.
pub fn pcm_f32_to_wav_bytes(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let byte_rate = sample_rate * 2;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits/sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
    out
}

/// Builds a pure-Rust multipart/form-data payload with `file` (`audio.wav`) and `model`.
fn build_multipart_wav(wav: &[u8], model: &str) -> (String, Vec<u8>) {
    let boundary = "----CoucouSttBoundary7a9e4c1b2f";
    let mut body = Vec::with_capacity(wav.len() + 512);
    let safe_model: String = model.chars().filter(|c| !matches!(c, '\r' | '\n' | '"')).collect();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{safe_model}\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

fn transcribe_remote(samples: &[f32], backend: SttBackend) -> Option<Transcript> {
    if samples.len() < (SAMPLE_RATE as usize) / 4 {
        return Some(Transcript::default());
    }
    let (cloud_model, custom_url) = {
        let c = stt_config().lock().unwrap();
        (c.cloud_model.clone(), c.custom_url.clone())
    };
    let (endpoint, model, key) = match backend {
        SttBackend::OpenAiApi => {
            let url = reqwest::Url::parse("https://api.openai.com/v1/audio/transcriptions").ok()?;
            let key = crate::secrets::get("stt-api-key")
                .or_else(|| crate::secrets::get("openai-api-key"))?;
            let model = if cloud_model.is_empty() { "gpt-4o-mini-transcribe".into() } else { cloud_model };
            (url, model, Some(key))
        }
        SttBackend::GroqApi => {
            let url = reqwest::Url::parse("https://api.groq.com/openai/v1/audio/transcriptions").ok()?;
            let key = crate::secrets::get("groq-api-key")
                .or_else(|| crate::secrets::get("stt-api-key"))?;
            let model = if cloud_model.is_empty() || cloud_model.starts_with("gpt-4o") {
                "whisper-large-v3-turbo".into()
            } else {
                cloud_model
            };
            (url, model, Some(key))
        }
        SttBackend::CustomStt => {
            let base = crate::net::normalise_server_url(&custom_url).ok()?;
            let url = if base.path().ends_with("audio/transcriptions") {
                base.clone()
            } else {
                reqwest::Url::parse(&crate::net::join(&base, "v1/audio/transcriptions")).ok()?
            };
            let key = crate::secrets::get("stt-api-key").or_else(|| crate::secrets::get("openai-compatible-key"));
            let model = if cloud_model.is_empty() { "whisper-1".into() } else { cloud_model };
            (url, model, key)
        }
        _ => return None,
    };

    let wav = pcm_f32_to_wav_bytes(samples, SAMPLE_RATE);
    let (ctype, body) = build_multipart_wav(&wav, &model);
    let text = tauri::async_runtime::block_on(async move {
        let client = crate::net::client(&endpoint, Duration::from_secs(30)).ok()?;
        let mut req = client.post(endpoint).header("Content-Type", ctype).body(body);
        if let Some(k) = key {
            req = req.bearer_auth(k);
        }
        let resp = req.send().await.ok()?;
        if !resp.status().is_success() {
            let st = resp.status();
            let err_body = crate::net::read_capped(resp, crate::net::MAX_ERROR_BODY).await.unwrap_or_default();
            crate::log::line(format!("speech: remote STT HTTP {st}: {}", crate::net::error_detail(&err_body)));
            return None;
        }
        let bytes = crate::net::read_capped(resp, crate::net::MAX_BODY).await.ok()?;
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        parsed["text"].as_str().map(|s| s.trim().to_string())
    })?;
    Some(Transcript { text, words: Vec::new() })
}

/// Transcribes 16 kHz mono audio via active local (`Parakeet` / `Whisper`) or Cloud BYOK backend.
pub fn transcribe(samples: &[f32]) -> Option<Transcript> {
    let backend = active_backend();
    if !backend.is_local() {
        return transcribe_remote(samples, backend);
    }
    IN_FLIGHT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    struct DropGuard;
    impl Drop for DropGuard {
        fn drop(&mut self) {
            touch_used();
            IN_FLIGHT.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let _guard = DropGuard;
    let rec = recognizer()?;
    let mut out = Transcript::default();
    for (offset, chunk) in audio::split_for_model(samples, SAMPLE_RATE, MAX_CHUNK_SECONDS) {
        if chunk.len() < (SAMPLE_RATE as usize) / 4 {
            continue;
        }
        let stream = rec.create_stream();
        let audio = padded(chunk);
        stream.accept_waveform(SAMPLE_RATE as i32, &audio);
        rec.decode(&stream);
        let Some(result) = stream.get_result() else { continue };
        // The words' times count from the start of the silence: take it off.
        let start = (offset as f64 - LEAD_SILENCE as f64) / SAMPLE_RATE as f64;
        let mut words = words_from_tokens(&result.tokens, result.timestamps.as_deref().unwrap_or(&[]), start, audio.len() as f64 / SAMPLE_RATE as f64);
        // A word the model places a hair into the silence starts with the audio.
        let from = offset as f64 / SAMPLE_RATE as f64;
        for w in &mut words {
            w.start = w.start.max(from);
            w.end = w.end.max(w.start);
        }
        let text = result.text.trim();
        if !text.is_empty() {
            if !out.text.is_empty() {
                out.text.push(' ');
            }
            out.text.push_str(text);
        }
        out.words.extend(words);
    }
    Some(out)
}

/// Parakeet's tokens (" Ne", " vous", " dem", "ande", "z") → words with times.
/// A token starting with a space starts a word; a word ends where the next
/// token begins (or a moment after its last token, for the last word).
pub fn words_from_tokens(tokens: &[String], timestamps: &[f32], offset: f64, length: f64) -> Vec<TimedWord> {
    let mut out: Vec<TimedWord> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        let at = offset + timestamps.get(i).copied().unwrap_or(0.0) as f64;
        let starts_word = token.starts_with(' ') || token.starts_with('▁') || out.is_empty();
        let piece = token.trim_start_matches([' ', '▁']);
        if starts_word {
            if let Some(last) = out.last_mut() {
                last.end = last.end.max(at);
            }
            if piece.is_empty() {
                continue;
            }
            out.push(TimedWord { text: piece.to_string(), start: at, end: at + 0.08 });
        } else if let Some(last) = out.last_mut() {
            last.text.push_str(piece);
            last.end = at + 0.08;
        }
    }
    if let Some(last) = out.last_mut() {
        last.end = (last.end + 0.25).min(offset + length).max(last.start);
    }
    out.retain(|w| !w.text.is_empty());
    out
}

// ── Who speaks when ───────────────────────────────────────────────────────────

/// The voices of a recording, as turns "0", "1"… Empty when it can't tell.
pub fn diarize(samples: &[f32]) -> Vec<Turn> {
    if !DIARIZER.is_present() || samples.len() < SAMPLE_RATE as usize * 2 {
        return Vec::new();
    }
    let mut config = OfflineSpeakerDiarizationConfig::default();
    config.segmentation.pyannote.model = Some(DIARIZER.path("segmentation.int8.onnx"));
    config.segmentation.num_threads = threads();
    config.embedding.model = Some(DIARIZER.path("embedding.onnx"));
    config.embedding.num_threads = threads();
    config.clustering.num_clusters = -1;
    // Higher than the default 0.5: a voice is not split in two over a call.
    config.clustering.threshold = 0.7;
    let Some(d) = OfflineSpeakerDiarization::create(&config) else {
        crate::log::line("diarizer could not be loaded");
        return Vec::new();
    };
    let Some(result) = d.process(samples) else { return Vec::new() };
    result
        .sort_by_start_time()
        .into_iter()
        .map(|s| Turn { speaker: s.speaker.to_string(), start: s.start as f64, end: s.end as f64 })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn tokens_make_words_with_their_times() {
        let words = words_from_tokens(
            &toks(&[" Ne", " vous", " dem", "ande", "z", " pas", "."]),
            &[0.0, 0.16, 0.32, 0.4, 0.56, 0.72, 0.8],
            10.0,
            2.0,
        );
        let texts: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, ["Ne", "vous", "demandez", "pas."]);
        assert!((words[2].start - 10.32).abs() < 1e-6);
        assert!(words[2].end >= 10.72 - 1e-9);
        assert!(words[3].end <= 12.0);
    }

    #[test]
    fn the_downloads_add_up() {
        assert_eq!(PARAKEET.total_size(), 652_184_281 + 11_845_275 + 6_355_277 + 93_939);
        assert!(DIARIZER.total_size() < 40_000_000);
        assert_eq!(WHISPER_BASE.total_size(), 29_120_534 + 130_672_026 + 816_730);
        assert_eq!(WHISPER_SMALL.total_size(), 112_442_483 + 262_226_114 + 816_730);
        for set in [&PARAKEET, &DIARIZER, &WHISPER_BASE, &WHISPER_SMALL] {
            for f in set.files {
                assert_eq!(f.sha256.len(), 64, "{}", f.name);
                assert!(f.url.starts_with("https://huggingface.co/"), "{}", f.name);
            }
        }
    }

    #[test]
    fn wav_and_multipart_encode_validly() {
        let wav = pcm_f32_to_wav_bytes(&[0.0, 0.5, -0.5], 16_000);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 6);
        let (ctype, body) = build_multipart_wav(&wav, "gpt-4o-mini-transcribe");
        assert!(ctype.starts_with("multipart/form-data; boundary="));
        assert!(String::from_utf8_lossy(&body).contains("name=\"model\"\r\n\r\ngpt-4o-mini-transcribe"));
    }
}

/// With the models downloaded: `COUCOU_TEST_WAV=… cargo test -- --ignored speech`.
#[cfg(test)]
mod with_models {
    #[test]
    fn the_model_hears_silence_around_the_words() {
        let chunk = vec![0.5f32; 1000];
        let audio = super::padded(&chunk);
        assert_eq!(audio.len(), super::LEAD_SILENCE + 1000 + super::TAIL_SILENCE);
        assert!(audio[..super::LEAD_SILENCE].iter().all(|&s| s == 0.0));
        assert_eq!(&audio[super::LEAD_SILENCE..super::LEAD_SILENCE + 1000], &chunk[..]);
        assert!(audio[super::LEAD_SILENCE + 1000..].iter().all(|&s| s == 0.0));
    }

    /// A dictation that starts with the microphone's click and the first word
    /// already under way (a French one, from `COUCOU_SUDDEN_WAV`, 16 kHz):
    /// Parakeet used to write half of it in English.
    /// `cargo test -p coucou --lib a_sudden_start -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn a_sudden_start_keeps_its_language() {
        let path = std::env::var("COUCOU_SUDDEN_WAV").expect("COUCOU_SUDDEN_WAV");
        let samples = super::audio::read_wav(std::path::Path::new(&path)).unwrap();
        let t = super::transcribe(&samples).expect("models");
        println!("{}", t.text);
        let english = ["that", "is", "for", "it", "when", "the"];
        let words: Vec<String> = t.text.split(|c: char| !c.is_alphabetic()).map(str::to_lowercase).collect();
        assert!(!words.iter().any(|w| english.contains(&w.as_str())), "{}", t.text);
        assert!(t.words.first().is_some_and(|w| w.start >= 0.0));
    }

    #[test]
    #[ignore]
    fn transcribes_a_recording() {
        let path = std::env::var("COUCOU_TEST_WAV").expect("COUCOU_TEST_WAV");
        let bytes = std::fs::read(&path).unwrap();
        let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
        let pcm: Vec<f32> = bytes[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        let mut r = super::audio::Resampler::new(rate);
        let mut samples = Vec::new();
        r.process(&pcm, &mut samples);
        let t = super::transcribe(&samples).expect("models");
        println!("{}\n{:?}", t.text, t.words.iter().map(|w| (&w.text, (w.start * 100.0).round() / 100.0)).collect::<Vec<_>>());
        assert!(!t.text.is_empty());
        let turns = super::diarize(&samples);
        println!("{turns:?}");
    }
}

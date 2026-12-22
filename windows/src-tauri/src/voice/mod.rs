// « OK Coucou » on Windows and Linux: say it, then ask anything. Port of the
// Mac's Voice/ (VoiceEngine.swift and its friends).
//
// While it is on, the microphone is open and a cheap energy detector cuts what
// you say into stretches; only a stretch of speech goes to Parakeet, on this
// computer, and only a stretch that starts with « OK Coucou » goes further:
// what you said after it goes to Claude with your own key (brain.rs), never
// the audio. Mochi shows it all in the pill at the bottom of the screen —
// listening, thinking, then the answer, said out loud by the system's voice
// (the pill's speechSynthesis) or ElevenLabs with your key.
//
// It stops listening while you dictate, while a call is recorded and while it
// speaks itself.

pub mod brain;
pub mod live;
pub mod router;
pub mod wake;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

use crate::flow::pill;
use crate::speech::{self, audio};

/// What the pill shows of a conversation.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct VoiceView {
    /// "listening", "thinking", "speaking", "paused".
    pub phase: String,
    /// What you said (after « OK Coucou » / wake phrase).
    pub heard: String,
    /// Coucou's answer.
    pub answer: String,
    /// Session is paused (mic off, PC actions halted, socket kept warm for instant resume).
    pub paused: bool,
    /// Mic is muted (assistant can finish speaking).
    pub muted: bool,
    /// True when Computer & MCP is enabled and the active voice model can control the PC.
    pub pc_armed: bool,
    /// Brief live action badge shown on Desktop Mochi (e.g. "Opening Calculator…").
    pub action: Option<String>,
}

/// Snapshot of the smart ● / ■ voice session button for Pill, Notch header, and Chat.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSessionSnapshot {
    /// "stopped", "listening", "paused", "muted", "speaking".
    pub state: String,
    pub active: bool,
    pub paused: bool,
    pub muted: bool,
    pub transport: String,
    pub pc_armed: bool,
}

struct Running {
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

/// Rust waits on these for the island's answers and the end of speech.
fn pending() -> &'static Mutex<HashMap<u64, mpsc::Sender<String>>> {
    static P: OnceLock<Mutex<HashMap<u64, mpsc::Sender<String>>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Whether any supported chat provider (Anthropic, OpenAI, Google, OpenRouter) has a key.
pub fn has_any_chat_key() -> bool {
    crate::secrets::present(crate::claude::KEY)
        || crate::openai_compat::PROVIDERS
            .iter()
            .any(|p| crate::secrets::present(p.key))
}

/// True when any cloud key OR connected local server (Ollama / LM Studio / custom) is available.
pub fn has_any_brain(app: &AppHandle) -> bool {
    if has_any_chat_key() {
        return true;
    }
    app.try_state::<crate::Shared>()
        .map(|s| {
            let g = s.settings.lock().unwrap();
            !g.ollama_url.trim().is_empty()
                || !g.lmstudio_url.trim().is_empty()
                || !g.custom_url.trim().is_empty()
        })
        .unwrap_or(false)
}

/// Whether always-on Wake Voice can run (Privacy Guard: requires local STT).
/// In Bidirectional Live mode, local STT listens only for the wake phrase and hands off to Live when heard.
pub fn wake_requirements_met(app: &AppHandle) -> bool {
    let is_live = crate::flow::get(app)
        .is_some_and(|f| f.store.lock().unwrap().prefs.voice_transport == "live");
    speech::is_local_backend()
        && speech::is_ready()
        && (has_any_brain(app) || (is_live && live::is_ready(app)))
}

/// Whether on-demand Voice Chat can run (supports local OR cloud BYOK STT, and standard OR Live transport).
pub fn requirements_met_for_chat(app: &AppHandle) -> bool {
    let is_live = crate::flow::get(app)
        .is_some_and(|f| f.store.lock().unwrap().prefs.voice_transport == "live");
    if is_live {
        return live::is_ready(app);
    }
    speech::is_ready() && has_any_brain(app)
}

/// Starts or stops always-on Wake listening (enforces Privacy Guard: local STT only).
pub fn sync(app: &AppHandle) {
    let (wanted, keep_mem) = crate::flow::get(app)
        .map(|f| {
            let p = &f.store.lock().unwrap().prefs;
            (p.voice, p.keep_voice_model_in_memory)
        })
        .unwrap_or((false, false));
    let mut running = RUNNING.lock().unwrap();
    match (wanted && wake_requirements_met(app), running.is_some()) {
        (true, false) => {
            let stop = Arc::new(AtomicBool::new(false));
            let app2 = app.clone();
            let stop2 = stop.clone();
            std::thread::Builder::new().name("coucou-voice".into()).spawn(move || run(app2, stop2, false)).ok();
            *running = Some(Running {
                stop,
                paused: Arc::new(AtomicBool::new(false)),
                muted: Arc::new(AtomicBool::new(false)),
            });
            speech::preload();
            crate::log::line("voice: « Wake Phrase » listening");
        }
        _ if wanted && running.is_none() && !wake_requirements_met(app) => {
            let is_live = crate::flow::get(app)
                .is_some_and(|f| f.store.lock().unwrap().prefs.voice_transport == "live");
            crate::log::line(format!(
                "voice: wake listening paused (live={is_live}, local_stt={}, stt_ready={}, has_brain={})",
                speech::is_local_backend(),
                speech::is_ready(),
                has_any_brain(app),
            ));
        }
        (false, true) => {
            if let Some(r) = running.take() {
                r.stop.store(true, Ordering::Relaxed);
            }
            let dictation = crate::flow::get(app).is_some_and(|f| f.store.lock().unwrap().prefs.enabled);
            if !dictation
                && (!keep_mem || !speech::is_local_backend())
                && !push_chat_active()
                && !crate::notes::is_recording(app)
            {
                speech::unload();
            }
            crate::log::line("voice: « Wake Phrase » off");
        }
        _ => {}
    }
}

static PUSH_CHAT: Mutex<Option<Running>> = Mutex::new(None);
static PENDING_LIVE_PROMPT: Mutex<Option<String>> = Mutex::new(None);

pub fn take_pending_live_prompt() -> Option<String> {
    PENDING_LIVE_PROMPT.lock().unwrap().take()
}

pub fn is_session_paused() -> bool {
    PUSH_CHAT
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|r| r.paused.load(Ordering::Relaxed))
}

pub fn is_session_muted() -> bool {
    PUSH_CHAT
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|r| r.muted.load(Ordering::Relaxed))
}

pub fn is_pc_armed(app: &AppHandle) -> bool {
    let desktop_on = app
        .try_state::<crate::Shared>()
        .is_some_and(|s| s.settings.lock().unwrap().desktop_control.enabled);
    if !desktop_on {
        return false;
    }
    let (transport, driver, live_model) = crate::flow::get(app)
        .map(|f| {
            let p = &f.store.lock().unwrap().prefs;
            (p.voice_transport.clone(), p.live_driver.clone(), p.live_model.clone())
        })
        .unwrap_or_else(|| ("standard".into(), "gemini_live".into(), String::new()));
    if transport == "live" {
        return match live::LiveDriverKind::parse(&driver) {
            live::LiveDriverKind::CustomWs => true,
            live::LiveDriverKind::GeminiLive => crate::openai_compat::is_multimodal_model("google", &live_model),
            live::LiveDriverKind::OpenAiRealtime => crate::openai_compat::is_multimodal_model("openai", &live_model),
        };
    }
    let settings = app
        .try_state::<crate::Shared>()
        .map(|s| s.settings.lock().unwrap().clone())
        .unwrap_or_default();
    let route = router::resolve_route(&settings, "");
    route.is_multimodal
}

fn build_session_snapshot(app: &AppHandle) -> VoiceSessionSnapshot {
    let (active, paused, muted) = {
        let g = PUSH_CHAT.lock().unwrap();
        match g.as_ref() {
            Some(r) => (
                true,
                r.paused.load(Ordering::Relaxed),
                r.muted.load(Ordering::Relaxed),
            ),
            None => (false, false, false),
        }
    };
    let transport = crate::flow::get(app)
        .map(|f| f.store.lock().unwrap().prefs.voice_transport.clone())
        .unwrap_or_else(|| "standard".into());
    let state = if !active {
        "stopped"
    } else if paused {
        "paused"
    } else if muted {
        "muted"
    } else {
        "listening"
    };
    VoiceSessionSnapshot {
        state: state.into(),
        active,
        paused,
        muted,
        transport,
        pc_armed: is_pc_armed(app),
    }
}

pub fn emit_session_state(app: &AppHandle) {
    let snap = build_session_snapshot(app);
    let _ = app.emit("voice-session-state", &snap);
    let _ = app.emit("voice-chat-state", snap.active && !snap.paused);
}

#[tauri::command]
pub fn voice_session_state(app: AppHandle) -> VoiceSessionSnapshot {
    build_session_snapshot(&app)
}

fn push_chat_active() -> bool {
    PUSH_CHAT.lock().unwrap().is_some()
}

/// On-demand Voice Chat active or Wake Voice listening (keeps model in memory while active).
pub fn is_listening() -> bool {
    RUNNING.lock().unwrap().is_some() || push_chat_active()
}

#[tauri::command]
pub fn voice_chat_active() -> bool {
    let g = PUSH_CHAT.lock().unwrap();
    g.as_ref().is_some_and(|r| !r.paused.load(Ordering::Relaxed))
}

fn start_push_chat(app: &AppHandle) -> bool {
    let mut guard = PUSH_CHAT.lock().unwrap();
    if let Some(r) = guard.as_ref() {
        r.paused.store(false, Ordering::Relaxed);
        r.muted.store(false, Ordering::Relaxed);
        drop(guard);
        emit_session_state(app);
        return true;
    }
    if !requirements_met_for_chat(app) {
        drop(guard);
        let is_live = crate::flow::get(app)
            .is_some_and(|f| f.store.lock().unwrap().prefs.voice_transport == "live");
        let msg = if is_live {
            crate::i18n::t("Add your Live or Google/OpenAI API key in Voice & Live settings.")
        } else {
            crate::i18n::t("Set up Speech & STT and an AI key in Voice & AI settings first.")
        };
        show(app, Some(VoiceView {
            phase: "speaking".into(),
            heard: crate::i18n::t("Voice Chat"),
            answer: msg,
            paused: false,
            muted: false,
            pc_armed: is_pc_armed(app),
            action: None,
        }));
        let app2 = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(4));
            show(&app2, None);
        });
        emit_session_state(app);
        return false;
    }
    let is_live = crate::flow::get(app)
        .is_some_and(|f| f.store.lock().unwrap().prefs.voice_transport == "live");
    let stop = Arc::new(AtomicBool::new(false));
    let paused = Arc::new(AtomicBool::new(false));
    let muted = Arc::new(AtomicBool::new(false));
    let app2 = app.clone();
    let stop2 = stop.clone();
    let paused2 = paused.clone();
    let muted2 = muted.clone();
    std::thread::Builder::new()
        .name(if is_live { "coucou-voice-live".into() } else { "coucou-voice-chat".into() })
        .spawn(move || {
            if is_live {
                live::run(app2.clone(), stop2, paused2, muted2);
            } else {
                run(app2.clone(), stop2, true);
            }
            *PUSH_CHAT.lock().unwrap() = None;
            emit_session_state(&app2);
        })
        .ok();
    *guard = Some(Running { stop, paused, muted });
    drop(guard);
    emit_session_state(app);
    true
}

/// Single smart button toggle:
/// - Stopped -> Start (turns Green ●)
/// - Listening -> Pause (turns Red ■, halts mic + PC actions, keeps session warm)
/// - Muted -> Unmute (turns Green ●)
/// - Paused -> Resume (turns Green ●)
#[tauri::command]
pub fn voice_smart_toggle(app: AppHandle) -> VoiceSessionSnapshot {
    let action = {
        let g = PUSH_CHAT.lock().unwrap();
        match g.as_ref() {
            None => "start",
            Some(r) if r.paused.load(Ordering::Relaxed) => "resume",
            Some(r) if r.muted.load(Ordering::Relaxed) => "unmute",
            Some(_) => "pause",
        }
    };
    match action {
        "start" => {
            let _ = start_push_chat(&app);
        }
        "resume" => {
            voice_session_resume(app.clone());
        }
        "unmute" => {
            voice_toggle_mute(app.clone());
        }
        _ => {
            voice_session_pause(app.clone());
        }
    }
    build_session_snapshot(&app)
}

#[tauri::command]
pub fn voice_session_pause(app: AppHandle) -> bool {
    let updated = {
        let g = PUSH_CHAT.lock().unwrap();
        if let Some(r) = g.as_ref() {
            r.paused.store(true, Ordering::Relaxed);
            true
        } else {
            false
        }
    };
    if updated {
        crate::desktop_control::guard::abort();
        let pc_armed = is_pc_armed(&app);
        show(&app, Some(VoiceView {
            phase: "paused".into(),
            heard: crate::i18n::t("Paused"),
            answer: String::new(),
            paused: true,
            muted: is_session_muted(),
            pc_armed,
            action: None,
        }));
        emit_session_state(&app);
    }
    updated
}

#[tauri::command]
pub fn voice_session_resume(app: AppHandle) -> bool {
    let updated = {
        let g = PUSH_CHAT.lock().unwrap();
        if let Some(r) = g.as_ref() {
            r.paused.store(false, Ordering::Relaxed);
            r.muted.store(false, Ordering::Relaxed);
            true
        } else {
            false
        }
    };
    if updated {
        crate::desktop_control::guard::reset_abort();
        let pc_armed = is_pc_armed(&app);
        show(&app, Some(VoiceView {
            phase: "listening".into(),
            heard: crate::i18n::t("Listening…"),
            answer: String::new(),
            paused: false,
            muted: false,
            pc_armed,
            action: None,
        }));
        emit_session_state(&app);
    } else {
        return start_push_chat(&app);
    }
    updated
}

#[tauri::command]
pub fn voice_toggle_mute(app: AppHandle) -> bool {
    let now_muted = {
        let g = PUSH_CHAT.lock().unwrap();
        if let Some(r) = g.as_ref() {
            let next = !r.muted.load(Ordering::Relaxed);
            r.muted.store(next, Ordering::Relaxed);
            Some(next)
        } else {
            None
        }
    };
    if let Some(muted) = now_muted {
        let pc_armed = is_pc_armed(&app);
        let paused = is_session_paused();
        show(&app, Some(VoiceView {
            phase: if paused { "paused".into() } else { "listening".into() },
            heard: if muted {
                crate::i18n::t("Mic muted")
            } else {
                crate::i18n::t("Listening…")
            },
            answer: String::new(),
            paused,
            muted,
            pc_armed,
            action: None,
        }));
        emit_session_state(&app);
        return muted;
    }
    false
}

#[tauri::command]
pub fn voice_session_stop(app: AppHandle) {
    let taken = PUSH_CHAT.lock().unwrap().take();
    if let Some(r) = taken {
        r.stop.store(true, Ordering::Relaxed);
    }
    crate::desktop_control::guard::abort();
    show(&app, None);
    emit_session_state(&app);
}

#[tauri::command]
pub fn voice_chat_toggle(app: AppHandle) -> bool {
    let snap = voice_smart_toggle(app);
    snap.active && !snap.paused
}

/// Starts again on another microphone.
pub fn restart(app: &AppHandle) {
    if let Some(r) = RUNNING.lock().unwrap().take() {
        r.stop.store(true, Ordering::Relaxed);
    }
    sync(app);
}

fn show(app: &AppHandle, view: Option<VoiceView>) {
    pill::update(app, |s| s.voice = view);
}

fn view_for(app: &AppHandle, phase: &str, heard: String, answer: String) -> VoiceView {
    VoiceView {
        phase: phase.into(),
        heard,
        answer,
        paused: is_session_paused(),
        muted: is_session_muted(),
        pc_armed: is_pc_armed(app),
        action: None,
    }
}

enum Mode {
    /// Waiting for « OK Coucou ».
    Wake,
    /// Heard « OK Coucou » alone: what comes next is the question.
    Command { text: String, until: Instant },
    /// Coucou asked something back: an answer comes without « OK Coucou ».
    FollowUp { until: Instant },
}

fn rms_energy(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

fn run(app: AppHandle, stop: Arc<AtomicBool>, push_once: bool) {
    let mic = crate::flow::get(&app).map(|f| f.store.lock().unwrap().prefs.mic.clone()).unwrap_or_default();
    let (tx, rx) = mpsc::channel::<Vec<f32>>();
    let capture = audio::Capture::start(audio::Source::Mic(if mic.is_empty() { None } else { Some(mic) }), move |s| {
        let _ = tx.send(s.to_vec());
    });
    let mut capture = match capture {
        Ok(c) => c,
        Err(err) => {
            crate::log::line(format!("voice: microphone: {err}"));
            if !push_once {
                *RUNNING.lock().unwrap() = None;
            }
            return;
        }
    };
    let session_timeout = crate::flow::get(&app)
        .map(|f| {
            let mins = f.store.lock().unwrap().prefs.voice_model_unload_minutes.clamp(1, 60);
            Duration::from_secs(u64::from(mins) * 60)
        })
        .unwrap_or_else(|| Duration::from_secs(300));
    let mut vad = wake::Vad::default();
    let mut mode = if push_once {
        show(&app, Some(view_for(&app, "listening", String::new(), String::new())));
        vad.hangover = 25;
        Mode::Command { text: String::new(), until: Instant::now() + session_timeout }
    } else {
        vad.hangover = 15;
        Mode::Wake
    };
    let mut brain = brain::Brain::default();
    let mut hide_at: Option<Instant> = None;
    let mut hush: Option<crate::flow::hush::Guard> = None;
    let quiet = || crate::flow::get(&app).is_some_and(|f| f.store.lock().unwrap().prefs.mute_others);

    // Separate transcription worker so WASAPI audio chunks are ALWAYS drained immediately
    // without causing "audio: A buffer underrun or overrun occurred." during Parakeet decode.
    let (seg_tx, seg_rx) = mpsc::sync_channel::<Vec<f32>>(3);
    let (txt_tx, txt_rx) = mpsc::channel::<String>();
    let stop_worker = stop.clone();
    std::thread::Builder::new()
        .name("coucou-voice-asr".into())
        .spawn(move || {
            while !stop_worker.load(Ordering::Relaxed) {
                match seg_rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(segment) => {
                        if let Some(t) = speech::transcribe(&segment) {
                            let text = t.text.trim().to_string();
                            if !text.is_empty() {
                                let _ = txt_tx.send(text);
                            }
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .ok();

    while !stop.load(Ordering::Relaxed) {
        let asking = matches!(mode, Mode::Command { .. } | Mode::FollowUp { .. });
        if asking && hush.is_none() {
            hush = crate::flow::hush::hush(quiet());
        } else if !asking {
            hush = None;
        }
        let chunk = match rx.recv_timeout(Duration::from_millis(120)) {
            Ok(c) => Some(c),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let now = Instant::now();
        if hide_at.is_some_and(|t| now > t) {
            hide_at = None;
            show(&app, None);
            if push_once {
                break;
            }
        }
        match &mode {
            Mode::Command { until, .. } | Mode::FollowUp { until } if now > *until => {
                if push_once {
                    show(&app, None);
                    break;
                }
                mode = Mode::Wake;
                vad.hangover = 25;
                show(&app, None);
            }
            _ => {}
        }
        if pill::dictating(&app) || crate::notes::is_recording(&app) || (!push_once && push_chat_active()) {
            vad.reset();
            while txt_rx.try_recv().is_ok() {}
            continue;
        }
        if let Some(chunk) = chunk {
            // Drain any extra queued mic chunks immediately before feeding VAD
            let mut batch = vec![chunk];
            while let Ok(more) = rx.try_recv() {
                batch.push(more);
            }
            let wake_sens = crate::flow::get(&app)
                .map(|f| f.store.lock().unwrap().prefs.wake_sensitivity)
                .unwrap_or(0.5);
            vad.sensitivity = wake_sens;
            for ch in batch {
                for segment in vad.feed(&ch) {
                    if segment.len() < speech::SAMPLE_RATE as usize * 35 / 100 {
                        continue;
                    }
                    // Skip near-silent segments to prevent idle CPU spikes, while keeping quiet laptop mics audible
                    // (trailing VAD hangover silence dilutes whole-segment RMS).
                    if matches!(mode, Mode::Wake) && rms_energy(&segment) < 0.0012 {
                        continue;
                    }
                    let _ = seg_tx.try_send(segment);
                }
            }
        }
        while let Ok(heard) = txt_rx.try_recv() {
            let wake_phrase = crate::flow::get(&app)
                .map(|f| f.store.lock().unwrap().prefs.wake_phrase.clone())
                .unwrap_or_else(|| "Minerva".into());
            let question = match &mut mode {
                Mode::Wake => match wake::after_wake_phrase(&heard, &wake_phrase) {
                    Some(rest) => {
                        crate::log::line(format!("voice: « {wake_phrase} » heard"));
                        let _ = app.emit(
                            "coucou://wake-word-detected",
                            json!({ "phrase": wake_phrase, "heard": heard }),
                        );
                        let is_live = crate::flow::get(&app)
                            .is_some_and(|f| f.store.lock().unwrap().prefs.voice_transport == "live");
                        if is_live {
                            let trailing = rest.trim().to_string();
                            if !trailing.is_empty() {
                                *PENDING_LIVE_PROMPT.lock().unwrap() = Some(trailing);
                            }
                            let app_live = app.clone();
                            std::thread::spawn(move || {
                                if !push_chat_active() {
                                    voice_chat_toggle(app_live);
                                }
                            });
                            hide_at = None;
                            continue;
                        }
                        hide_at = None;
                        if crate::flow::text::word_count(&rest) >= 2 {
                            Some(rest)
                        } else {
                            show(&app, Some(view_for(&app, "listening", rest.clone(), String::new())));
                            mode = Mode::Command { text: rest, until: now + Duration::from_secs(7) };
                            vad.hangover = 40;
                            None
                        }
                    }
                    None => {
                        crate::log::line(format!("voice: wake heard « {heard} » (waiting for « {wake_phrase} »)"));
                        None
                    }
                },
                Mode::Command { text, .. } => {
                    let full = format!("{text} {heard}").trim().to_string();
                    Some(full)
                }
                Mode::FollowUp { .. } => Some(heard),
            };
            let Some(question) = question else { continue };
            mode = if push_once {
                Mode::FollowUp { until: Instant::now() + session_timeout }
            } else {
                Mode::Wake
            };
            vad.hangover = if push_once { 25 } else { 15 };
            show(&app, Some(view_for(&app, "thinking", question.clone(), String::new())));
            let reply = brain.respond(&app, &question);
            let answer = reply.as_ref().map(|r| r.text.clone()).unwrap_or_default();
            if answer.is_empty() {
                let done = reply.as_ref().is_some_and(|r| r.acted);
                let err_detail = reply.and_then(|r| r.error);
                let msg = if done {
                    "✓".into()
                } else if let Some(err) = err_detail {
                    err
                } else {
                    crate::i18n::t("Coucou couldn't answer: check your AI provider or key in Settings → Chat.")
                };
                show(&app, Some(view_for(
                    &app,
                    if push_once { "listening" } else { "speaking" },
                    question,
                    msg,
                )));
                if push_once {
                    mode = Mode::FollowUp { until: Instant::now() + session_timeout };
                    vad.hangover = 25;
                } else {
                    hide_at = Some(Instant::now() + Duration::from_secs(5));
                }
                continue;
            }
            show(&app, Some(view_for(&app, "speaking", question.clone(), answer.clone())));
            speak(&app, &answer);
            vad.reset();
            while rx.try_recv().is_ok() {}
            while txt_rx.try_recv().is_ok() {}
            if push_once {
                // Keep Voice Chat listening continuously until the user toggles it off or the inactivity limit elapses.
                mode = Mode::FollowUp { until: Instant::now() + session_timeout };
                vad.hangover = 25;
                show(&app, Some(view_for(&app, "listening", String::new(), answer)));
            } else if answer.trim_end().ends_with('?') {
                mode = Mode::FollowUp { until: Instant::now() + Duration::from_secs(12) };
                vad.hangover = 25;
                show(&app, Some(view_for(&app, "listening", String::new(), answer)));
            } else {
                hide_at = Some(Instant::now() + Duration::from_secs(6));
            }
        }
    }
    capture.stop();
    show(&app, None);
}

// ── Speaking ──────────────────────────────────────────────────────────────────

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Say {
    id: u64,
    text: String,
    lang: Option<&'static str>,
    /// ElevenLabs' MP3, base64.
    audio: Option<String>,
    gender: String,
}

/// Says `text` and returns once it is said (or after a sensible time).
fn speak(app: &AppHandle, text: &str) {
    let (output, gender) = crate::flow::get(app)
        .map(|f| {
            let p = &f.store.lock().unwrap().prefs;
            (p.voice_output.clone(), p.voice_gender.clone())
        })
        .unwrap_or_else(|| ("system".into(), "female".into()));
    if output == "off" {
        std::thread::sleep(Duration::from_millis(1500));
        return;
    }
    let audio = if output == "elevenlabs" { elevenlabs(text, &gender).map(|mp3| base64(&mp3)) } else { None };
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel();
    pending().lock().unwrap().insert(id, tx);
    let _ = app.emit_to(pill::LABEL, "voice-say", Say { id, text: text.into(), lang: wake::speech_lang(text), audio, gender });
    let words = crate::flow::text::word_count(text) as u64;
    let _ = rx.recv_timeout(Duration::from_millis(4000 + words * 600));
    pending().lock().unwrap().remove(&id);
}

/// The pill says it has finished speaking (`id`), or the island answers a question.
#[tauri::command]
pub fn voice_done(id: u64, text: Option<String>) {
    if let Some(tx) = pending().lock().unwrap().remove(&id) {
        let _ = tx.send(text.unwrap_or_default());
    }
}

/// Where the webview has no voice (WebKitGTK often): speech-dispatcher or
/// espeak-ng, when installed.
#[tauri::command]
pub async fn voice_say_native(text: String, lang: Option<String>) -> bool {
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "linux")]
        {
            let lang = lang.unwrap_or_default();
            let short = lang.split('-').next().unwrap_or("").to_string();
            if let Some(spd) = crate::platform::find_on_path("spd-say") {
                let mut cmd = std::process::Command::new(spd);
                cmd.arg("-w");
                if !short.is_empty() {
                    cmd.args(["-l", &short]);
                }
                return cmd.arg(&text).status().is_ok_and(|s| s.success());
            }
            if let Some(espeak) = crate::platform::find_on_path("espeak-ng") {
                let mut cmd = std::process::Command::new(espeak);
                if !short.is_empty() {
                    cmd.args(["-v", &short]);
                }
                return cmd.arg(&text).status().is_ok_and(|s| s.success());
            }
            false
        }
        #[cfg(windows)]
        {
            let _ = (text, lang);
            false
        }
    })
    .await
    .unwrap_or(false)
}

/// ElevenLabs' MP3 for `text`, with the user's key; None and the system voice speaks.
fn elevenlabs(text: &str, gender: &str) -> Option<Vec<u8>> {
    let key = crate::secrets::get("elevenlabs-api-key")?;
    tauri::async_runtime::block_on(async {
        let client = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().ok()?;
        let voices: Value = client.get("https://api.elevenlabs.io/v1/voices").header("xi-api-key", &key).send().await.ok()?.json().await.ok()?;
        let voice = pick_voice(voices["voices"].as_array()?, gender)?;
        let response = client
            .post(format!("https://api.elevenlabs.io/v1/text-to-speech/{voice}?output_format=mp3_44100_128"))
            .header("xi-api-key", &key)
            .header("accept", "audio/mpeg")
            .json(&json!({ "text": text, "model_id": "eleven_flash_v2_5" }))
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            crate::log::line(format!("voice: ElevenLabs {}", response.status()));
            return None;
        }
        Some(response.bytes().await.ok()?.to_vec())
    })
}

/// First English voice of the gender (a young one first for a man); else any
/// voice of the gender; else the first one. Same choice as the Mac.
pub fn pick_voice(voices: &[Value], gender: &str) -> Option<String> {
    let label = |v: &Value, k: &str| v["labels"][k].as_str().unwrap_or("").to_lowercase();
    let english = |v: &Value| {
        let lang = label(v, "language");
        if !lang.is_empty() {
            return lang.starts_with("en");
        }
        let accent = label(v, "accent");
        accent.is_empty() || ["american", "british", "australian", "irish", "english", "us", "uk"].iter().any(|a| accent.contains(a))
    };
    let of_gender: Vec<&Value> = voices.iter().filter(|v| label(v, "gender") == gender).collect();
    let english_ones: Vec<&&Value> = of_gender.iter().filter(|v| english(v)).collect();
    let young = if gender == "male" { english_ones.iter().find(|v| label(v, "age").contains("young")).copied() } else { None };
    let v = young.or_else(|| english_ones.first().copied()).copied().or_else(|| of_gender.first().copied()).or_else(|| voices.first())?;
    v["voice_id"].as_str().map(String::from)
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

// ── The tools ─────────────────────────────────────────────────────────────────

/// Asks the island (it knows the pills and the services' data) and waits for its answer.
pub fn ask_island(app: &AppHandle, kind: &str, input: Value) -> Option<String> {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel();
    pending().lock().unwrap().insert(id, tx);
    let _ = app.emit_to(crate::island::WINDOW_LABEL, "voice-ask", json!({ "id": id, "kind": kind, "input": input }));
    let answer = rx.recv_timeout(Duration::from_secs(5)).ok();
    pending().lock().unwrap().remove(&id);
    answer
}

/// Runs one of Claude's tools: what goes back to Claude, and whether something changed.
pub fn run_tool(app: &AppHandle, name: &str, input: &Value) -> (String, bool) {
    match name {
        "pills" => {
            let answer = ask_island(app, "pills", input.clone()).unwrap_or_else(|| "the island did not answer".into());
            let acted = input["action"].as_str() != Some("list") && !answer.contains("unknown");
            (answer, acted)
        }
        "desktop_ui_tree" => crate::desktop_control::tool_ui_tree(),
        "desktop_screenshot" => crate::desktop_control::tool_screenshot(app),
        "desktop_action" => crate::desktop_control::tool_action(app, input),
        "service_info" => (ask_island(app, "info", json!({})).unwrap_or_else(|| "no data".into()), false),
        "music" => music(app, input),
        "open_app" => open_app(input["name"].as_str().unwrap_or("")),
        "prepare_email" => {
            let to = input["recipient"].as_str().unwrap_or("").trim().to_string();
            if !to.contains('@') {
                return ("No email address: ask the user to spell it.".into(), false);
            }
            let enc = |s: &str| -> String {
                s.bytes()
                    .map(|b| match b {
                        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
                        _ => format!("%{b:02X}"),
                    })
                    .collect()
            };
            let url = format!(
                "mailto:{}?subject={}&body={}",
                enc(&to).replace("%40", "@"),
                enc(input["subject"].as_str().unwrap_or("")),
                enc(input["body"].as_str().unwrap_or(""))
            );
            crate::platform::open_url(&url);
            (format!("The mail app opened with the email to {to}. Nothing is sent until the user sends it."), true)
        }
        _ => (format!("unknown tool {name}"), false),
    }
}

fn music(app: &AppHandle, input: &Value) -> (String, bool) {
    let action = input["action"].as_str().unwrap_or("");
    let (control, value) = match action {
        "play_pause" => ("playPause", None),
        "next" => ("next", None),
        "previous" => ("previous", None),
        "set_volume" => ("volume", Some(input["volume"].as_f64().unwrap_or(50.0).clamp(0.0, 100.0))),
        "search" => {
            let q = input["query"].as_str().unwrap_or("").trim();
            if q.is_empty() {
                return ("missing query".into(), false);
            }
            let encoded: String = q.chars().map(|c| if c.is_alphanumeric() { c.to_string() } else { "%20".into() }).collect();
            crate::platform::open_url(&format!("spotify:search:{encoded}"));
            return (format!("Spotify opened on a search for {q}: the user picks what to play."), true);
        }
        _ => return ("unknown action".into(), false),
    };
    let app2 = app.clone();
    let done = tauri::async_runtime::block_on(crate::spotify::spotify_control(app2, control.into(), value));
    if done {
        ("done".into(), true)
    } else {
        ("No active media player responded: start playing music or open a player first.".into(), false)
    }
}

/// Opens an app whose name matches: a Start menu shortcut on Windows, a
/// .desktop entry on Linux. Nothing else is ever run.
fn open_app(name: &str) -> (String, bool) {
    let wanted = wake::normalize(name);
    if wanted.is_empty() {
        return ("no name".into(), false);
    }
    match find_app(&wanted) {
        Some((label, launch)) => {
            launch();
            (format!("{label} opened"), true)
        }
        None => (format!("No app named {name} on this computer."), false),
    }
}

#[cfg(windows)]
fn find_app(wanted: &str) -> Option<(String, Box<dyn FnOnce()>)> {
    let builtin: Option<(&str, &str)> = match wanted {
        "settings" | "windows settings" | "setting" => Some(("Settings", "ms-settings:")),
        "calculator" | "calc" => Some(("Calculator", "calc.exe")),
        "notepad" | "notes" => Some(("Notepad", "notepad.exe")),
        "explorer" | "file explorer" | "files" => Some(("File Explorer", "explorer.exe")),
        "task manager" | "taskmgr" => Some(("Task Manager", "taskmgr.exe")),
        "terminal" | "windows terminal" => Some(("Terminal", "wt.exe")),
        "cmd" | "command prompt" => Some(("Command Prompt", "cmd.exe")),
        "paint" => Some(("Paint", "mspaint.exe")),
        "chrome" | "google chrome" => Some(("Google Chrome", "chrome")),
        "edge" | "microsoft edge" => Some(("Microsoft Edge", "msedge")),
        "vscode" | "vs code" | "code" => Some(("VS Code", "code")),
        _ => None,
    };
    if let Some((label, target)) = builtin {
        let lbl = label.to_string();
        let tgt = target.to_string();
        return Some((
            lbl,
            Box::new(move || {
                if tgt.ends_with(':') {
                    crate::platform::open_url(&tgt);
                } else {
                    let mut cmd = std::process::Command::new("cmd");
                    cmd.args(["/C", "start", "", &tgt]);
                    let _ = crate::platform::no_console(&mut cmd).spawn();
                }
            }),
        ));
    }
    let mut roots = Vec::new();
    if let Some(p) = std::env::var_os("APPDATA") {
        roots.push(std::path::PathBuf::from(p).join("Microsoft\\Windows\\Start Menu\\Programs"));
    }
    if let Some(p) = std::env::var_os("ProgramData") {
        roots.push(std::path::PathBuf::from(p).join("Microsoft\\Windows\\Start Menu\\Programs"));
    }
    let mut best: Option<(usize, std::path::PathBuf)> = None;
    let mut stack = roots;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let path = e.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                let stem = wake::normalize(&path.file_stem().unwrap_or_default().to_string_lossy());
                let score = if stem == wanted { 0 } else if stem.starts_with(wanted) { 1 } else if stem.contains(wanted) { 2 } else { continue };
                if best.as_ref().is_none_or(|(s, p)| score < *s || (score == *s && path.as_os_str().len() < p.as_os_str().len())) {
                    best = Some((score, path));
                }
            }
        }
    }
    let (_, path) = best?;
    let label = path.file_stem()?.to_string_lossy().to_string();
    Some((
        label,
        Box::new(move || {
            let mut cmd = std::process::Command::new("cmd");
            cmd.args(["/C", "start", "", &path.to_string_lossy()]);
            let _ = crate::platform::no_console(&mut cmd).spawn();
        }),
    ))
}

#[cfg(target_os = "linux")]
fn find_app(wanted: &str) -> Option<(String, Box<dyn FnOnce()>)> {
    let mut dirs = vec![std::path::PathBuf::from("/usr/share/applications"), std::path::PathBuf::from("/var/lib/flatpak/exports/share/applications")];
    dirs.push(crate::platform::home_dir().join(".local/share/applications"));
    dirs.push(crate::platform::home_dir().join(".local/share/flatpak/exports/share/applications"));
    let mut best: Option<(usize, String, String)> = None;
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().is_none_or(|x| x != "desktop") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            if text.lines().any(|l| l.trim() == "NoDisplay=true") {
                continue;
            }
            let Some(app_name) = text.lines().find_map(|l| l.strip_prefix("Name=")).map(str::trim) else { continue };
            let n = wake::normalize(app_name);
            let score = if n == wanted { 0 } else if n.starts_with(wanted) { 1 } else if n.contains(wanted) { 2 } else { continue };
            let id = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
            if best.as_ref().is_none_or(|(s, _, _)| score < *s) {
                best = Some((score, app_name.to_string(), id));
            }
        }
    }
    let (_, label, id) = best?;
    Some((label, Box::new(move || {
        let mut cmd = std::process::Command::new("gtk-launch");
        cmd.arg(&id);
        let _ = crate::platform::no_console(&mut cmd).spawn();
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(base64(b""), "");
    }

    #[test]
    fn the_voice_is_picked_like_on_the_mac() {
        let voices: Vec<Value> = serde_json::from_str(r#"[
            {"voice_id":"a","labels":{"gender":"male","accent":"american","age":"middle aged"}},
            {"voice_id":"b","labels":{"gender":"male","accent":"british","age":"young"}},
            {"voice_id":"c","labels":{"gender":"female","accent":"american"}},
            {"voice_id":"d","labels":{"gender":"female","language":"fr"}}
        ]"#).unwrap();
        assert_eq!(pick_voice(&voices, "male").as_deref(), Some("b"));
        assert_eq!(pick_voice(&voices, "female").as_deref(), Some("c"));
        assert_eq!(pick_voice(&[], "female"), None);
    }
}

/// With the models downloaded: `COUCOU_TEST_WAKE_WAV=… cargo test -- --ignored wake_in`.
#[cfg(test)]
mod with_models {
    #[test]
    #[ignore]
    fn hears_the_wake_phrase_in_a_recording() {
        let path = std::env::var("COUCOU_TEST_WAKE_WAV").expect("COUCOU_TEST_WAKE_WAV");
        let bytes = std::fs::read(&path).unwrap();
        let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
        let pcm: Vec<f32> = bytes[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        let mut r = crate::speech::audio::Resampler::new(rate);
        let mut samples = Vec::new();
        r.process(&pcm, &mut samples);
        let mut vad = super::wake::Vad::default();
        let mut heard = Vec::new();
        for chunk in samples.chunks(1600) {
            for segment in vad.feed(chunk) {
                let text = crate::speech::transcribe(&segment).expect("models").text;
                println!("segment {:.2} s: {text}", segment.len() as f32 / 16_000.0);
                heard.push(super::wake::after_wake(&text));
            }
        }
        println!("{heard:?}");
        assert!(heard.iter().any(|h| h.as_deref().is_some_and(|q| !q.is_empty())));
    }
}

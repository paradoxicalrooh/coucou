//! Coucoudoro Focus Timer, task checklist, and stopwatch state machine.
//! Ported from macOS `CoucoudoroEngine.swift` with deadline-anchored transitions,
//! work/short-break/long-break cycles, JSON persistence, and zero CPU while idle.

use std::fs;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::settings::{config_dir, FocusSettings, Settings};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CoucoudoroPhase {
    Idle,
    Work,
    ShortBreak,
    LongBreak,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusTask {
    pub id: String,
    pub title: String,
    pub done: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopwatchSnapshot {
    pub running: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusSnapshot {
    pub phase: CoucoudoroPhase,
    pub running: bool,
    pub remaining_seconds: u32,
    pub total_seconds: u32,
    pub round: u32,
    pub rounds_before_long_break: u32,
    pub work_minutes: u32,
    pub short_break_minutes: u32,
    pub long_break_minutes: u32,
    pub tasks: Vec<FocusTask>,
    pub stopwatch: StopwatchSnapshot,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct FocusDiskState {
    #[serde(default)]
    tasks: Vec<FocusTask>,
}

struct EngineState {
    phase: CoucoudoroPhase,
    running: bool,
    paused_remaining_secs: u32,
    total_secs: u32,
    phase_end_epoch_ms: Option<i64>,
    round: u32,
    cfg: FocusSettings,
    tasks: Vec<FocusTask>,
    sw_running: bool,
    sw_acc_ms: u64,
    sw_started_ms: Option<i64>,
    next_id: u64,
}

impl Default for EngineState {
    fn default() -> Self {
        let cfg = FocusSettings::default();
        let disk = load_disk();
        Self {
            phase: CoucoudoroPhase::Idle,
            running: false,
            paused_remaining_secs: cfg.work_minutes * 60,
            total_secs: cfg.work_minutes * 60,
            phase_end_epoch_ms: None,
            round: 1,
            cfg,
            tasks: disk.tasks,
            sw_running: false,
            sw_acc_ms: 0,
            sw_started_ms: None,
            next_id: 1,
        }
    }
}

static ENGINE: LazyLock<Mutex<EngineState>> = LazyLock::new(|| Mutex::new(EngineState::default()));

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn focus_path() -> PathBuf {
    config_dir().join("focus.json")
}

fn load_disk() -> FocusDiskState {
    fs::read_to_string(focus_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_disk(tasks: &[FocusTask]) {
    let path = focus_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&FocusDiskState { tasks: tasks.to_vec() }) {
        let _ = fs::write(path, json);
    }
}

fn clamp_minutes(v: u32, fallback: u32) -> u32 {
    if v == 0 { fallback } else { v.clamp(1, 120) }
}

fn phase_duration_secs(cfg: &FocusSettings, phase: CoucoudoroPhase) -> u32 {
    match phase {
        CoucoudoroPhase::Idle | CoucoudoroPhase::Work => clamp_minutes(cfg.work_minutes, 25) * 60,
        CoucoudoroPhase::ShortBreak => clamp_minutes(cfg.short_break_minutes, 5) * 60,
        CoucoudoroPhase::LongBreak => clamp_minutes(cfg.long_break_minutes, 15) * 60,
    }
}

/// Pure transition function matching `CoucoudoroEngine.swift` semantics:
/// advances past elapsed phase deadlines using work -> short/long break -> work.
fn advance_due(state: &mut EngineState, now_ms: i64) -> Option<&'static str> {
    if !state.running {
        return None;
    }
    let Some(mut end_ms) = state.phase_end_epoch_ms else {
        return None;
    };
    if now_ms < end_ms {
        return None;
    }

    let mut cue: Option<&'static str> = None;
    let max_rounds = state.cfg.rounds_before_long_break.max(1);
    while now_ms >= end_ms {
        match state.phase {
            CoucoudoroPhase::Idle | CoucoudoroPhase::ShortBreak | CoucoudoroPhase::LongBreak => {
                if state.phase == CoucoudoroPhase::LongBreak {
                    state.round = 1;
                } else if state.phase == CoucoudoroPhase::ShortBreak {
                    state.round += 1;
                }
                state.phase = CoucoudoroPhase::Work;
                cue = Some("workStarts");
            }
            CoucoudoroPhase::Work => {
                if state.round >= max_rounds {
                    state.phase = CoucoudoroPhase::LongBreak;
                } else {
                    state.phase = CoucoudoroPhase::ShortBreak;
                }
                cue = Some("breakStarts");
            }
        }
        let secs = phase_duration_secs(&state.cfg, state.phase);
        state.total_secs = secs;
        end_ms += (secs as i64) * 1000;
        if !state.cfg.auto_start_breaks && state.phase != CoucoudoroPhase::Work {
            state.running = false;
            state.phase_end_epoch_ms = None;
            state.paused_remaining_secs = secs;
            return cue;
        }
    }
    state.phase_end_epoch_ms = Some(end_ms);
    state.paused_remaining_secs = ((end_ms - now_ms).max(0) / 1000) as u32;
    cue
}

fn build_snapshot(state: &mut EngineState, now_ms: i64) -> FocusSnapshot {
    let remaining = if state.running {
        state
            .phase_end_epoch_ms
            .map(|end| (((end - now_ms).max(0) + 999) / 1000) as u32)
            .unwrap_or(state.paused_remaining_secs)
    } else if state.phase == CoucoudoroPhase::Idle {
        phase_duration_secs(&state.cfg, CoucoudoroPhase::Work)
    } else {
        state.paused_remaining_secs
    };

    let sw_elapsed = if state.sw_running {
        let delta = state.sw_started_ms.map(|s| (now_ms - s).max(0) as u64).unwrap_or(0);
        state.sw_acc_ms.saturating_add(delta)
    } else {
        state.sw_acc_ms
    };

    FocusSnapshot {
        phase: state.phase,
        running: state.running,
        remaining_seconds: remaining,
        total_seconds: state.total_secs.max(1),
        round: state.round,
        rounds_before_long_break: state.cfg.rounds_before_long_break.max(1),
        work_minutes: clamp_minutes(state.cfg.work_minutes, 25),
        short_break_minutes: clamp_minutes(state.cfg.short_break_minutes, 5),
        long_break_minutes: clamp_minutes(state.cfg.long_break_minutes, 15),
        tasks: state.tasks.clone(),
        stopwatch: StopwatchSnapshot {
            running: state.sw_running,
            elapsed_ms: sw_elapsed,
        },
    }
}

pub fn sync_settings(settings: &Settings) {
    let mut st = ENGINE.lock().unwrap();
    st.cfg = settings.focus.clone();
    if st.phase == CoucoudoroPhase::Idle && !st.running {
        let secs = phase_duration_secs(&st.cfg, CoucoudoroPhase::Work);
        st.total_secs = secs;
        st.paused_remaining_secs = secs;
    }
}

fn emit_snapshot(app: &AppHandle, snap: &FocusSnapshot, cue: Option<&'static str>) {
    let _ = app.emit("focus-updated", snap);
    if let Some(kind) = cue {
        let _ = app.emit("coucoudoro-cue", kind);
    }
}

pub fn start_poller(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
            let (should_emit, snap, cue) = {
                let mut st = ENGINE.lock().unwrap();
                if !st.running && !st.sw_running {
                    continue;
                }
                let now = now_epoch_ms();
                let cue = advance_due(&mut st, now);
                let snap = build_snapshot(&mut st, now);
                (true, snap, cue)
            };
            if should_emit {
                emit_snapshot(&app, &snap, cue);
            }
        }
    });
}

#[tauri::command]
pub fn focus_state() -> FocusSnapshot {
    let mut st = ENGINE.lock().unwrap();
    let now = now_epoch_ms();
    let _ = advance_due(&mut st, now);
    build_snapshot(&mut st, now)
}

#[tauri::command]
pub fn focus_start(app: AppHandle) -> FocusSnapshot {
    let mut st = ENGINE.lock().unwrap();
    let now = now_epoch_ms();
    if st.phase == CoucoudoroPhase::Idle {
        st.phase = CoucoudoroPhase::Work;
        let secs = phase_duration_secs(&st.cfg, CoucoudoroPhase::Work);
        st.total_secs = secs;
        st.paused_remaining_secs = secs;
    }
    if !st.running {
        let rem = st.paused_remaining_secs.max(1);
        st.phase_end_epoch_ms = Some(now + (rem as i64) * 1000);
        st.running = true;
    }
    let snap = build_snapshot(&mut st, now);
    emit_snapshot(&app, &snap, None);
    snap
}

#[tauri::command]
pub fn focus_pause(app: AppHandle) -> FocusSnapshot {
    let mut st = ENGINE.lock().unwrap();
    let now = now_epoch_ms();
    if st.running {
        let rem = st
            .phase_end_epoch_ms
            .map(|end| (((end - now).max(0) + 999) / 1000) as u32)
            .unwrap_or(st.paused_remaining_secs);
        st.paused_remaining_secs = rem;
        st.phase_end_epoch_ms = None;
        st.running = false;
    }
    let snap = build_snapshot(&mut st, now);
    emit_snapshot(&app, &snap, None);
    snap
}

#[tauri::command]
pub fn focus_reset(app: AppHandle) -> FocusSnapshot {
    let mut st = ENGINE.lock().unwrap();
    let now = now_epoch_ms();
    st.phase = CoucoudoroPhase::Idle;
    st.running = false;
    st.phase_end_epoch_ms = None;
    st.round = 1;
    let secs = phase_duration_secs(&st.cfg, CoucoudoroPhase::Work);
    st.total_secs = secs;
    st.paused_remaining_secs = secs;
    let snap = build_snapshot(&mut st, now);
    emit_snapshot(&app, &snap, None);
    snap
}

#[tauri::command]
pub fn focus_skip(app: AppHandle) -> FocusSnapshot {
    let mut st = ENGINE.lock().unwrap();
    let now = now_epoch_ms();
    let max_rounds = st.cfg.rounds_before_long_break.max(1);
    let cue = match st.phase {
        CoucoudoroPhase::Idle | CoucoudoroPhase::ShortBreak | CoucoudoroPhase::LongBreak => {
            if st.phase == CoucoudoroPhase::LongBreak {
                st.round = 1;
            } else if st.phase == CoucoudoroPhase::ShortBreak {
                st.round += 1;
            }
            st.phase = CoucoudoroPhase::Work;
            "workStarts"
        }
        CoucoudoroPhase::Work => {
            st.phase = if st.round >= max_rounds {
                CoucoudoroPhase::LongBreak
            } else {
                CoucoudoroPhase::ShortBreak
            };
            "breakStarts"
        }
    };
    let secs = phase_duration_secs(&st.cfg, st.phase);
    st.total_secs = secs;
    st.paused_remaining_secs = secs;
    if st.running {
        st.phase_end_epoch_ms = Some(now + (secs as i64) * 1000);
    } else {
        st.phase_end_epoch_ms = None;
    }
    let snap = build_snapshot(&mut st, now);
    emit_snapshot(&app, &snap, Some(cue));
    snap
}

#[tauri::command]
pub fn focus_add_task(app: AppHandle, title: String) -> FocusSnapshot {
    let clean = title.trim().to_string();
    let mut st = ENGINE.lock().unwrap();
    let now = now_epoch_ms();
    if !clean.is_empty() {
        let id_num = st.next_id;
        st.next_id += 1;
        st.tasks.push(FocusTask {
            id: format!("task-{now}-{id_num}"),
            title: clean,
            done: false,
            created_at: now,
        });
        save_disk(&st.tasks);
    }
    let snap = build_snapshot(&mut st, now);
    emit_snapshot(&app, &snap, None);
    snap
}

#[tauri::command]
pub fn focus_toggle_task(app: AppHandle, id: String) -> FocusSnapshot {
    let mut st = ENGINE.lock().unwrap();
    let now = now_epoch_ms();
    if let Some(t) = st.tasks.iter_mut().find(|t| t.id == id) {
        t.done = !t.done;
        save_disk(&st.tasks);
    }
    let snap = build_snapshot(&mut st, now);
    emit_snapshot(&app, &snap, None);
    snap
}

#[tauri::command]
pub fn focus_delete_task(app: AppHandle, id: String) -> FocusSnapshot {
    let mut st = ENGINE.lock().unwrap();
    let now = now_epoch_ms();
    st.tasks.retain(|t| t.id != id);
    save_disk(&st.tasks);
    let snap = build_snapshot(&mut st, now);
    emit_snapshot(&app, &snap, None);
    snap
}

#[tauri::command]
pub fn stopwatch_toggle(app: AppHandle) -> FocusSnapshot {
    let mut st = ENGINE.lock().unwrap();
    let now = now_epoch_ms();
    if st.sw_running {
        let delta = st.sw_started_ms.map(|s| (now - s).max(0) as u64).unwrap_or(0);
        st.sw_acc_ms = st.sw_acc_ms.saturating_add(delta);
        st.sw_started_ms = None;
        st.sw_running = false;
    } else {
        st.sw_started_ms = Some(now);
        st.sw_running = true;
    }
    let snap = build_snapshot(&mut st, now);
    emit_snapshot(&app, &snap, None);
    snap
}

#[tauri::command]
pub fn stopwatch_reset(app: AppHandle) -> FocusSnapshot {
    let mut st = ENGINE.lock().unwrap();
    let now = now_epoch_ms();
    st.sw_running = false;
    st.sw_acc_ms = 0;
    st.sw_started_ms = None;
    let snap = build_snapshot(&mut st, now);
    emit_snapshot(&app, &snap, None);
    snap
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_transitions_follow_work_short_and_long_breaks() {
        let mut st = EngineState {
            phase: CoucoudoroPhase::Work,
            running: true,
            paused_remaining_secs: 60,
            total_secs: 1500,
            phase_end_epoch_ms: Some(1_000),
            round: 1,
            cfg: FocusSettings {
                work_minutes: 25,
                short_break_minutes: 5,
                long_break_minutes: 15,
                rounds_before_long_break: 2,
                auto_start_breaks: true,
                show_compact_timer: true,
            },
            ..Default::default()
        };
        assert_eq!(advance_due(&mut st, 1_500), Some("breakStarts"));
        assert_eq!(st.phase, CoucoudoroPhase::ShortBreak);

        st.phase_end_epoch_ms = Some(2_000);
        assert_eq!(advance_due(&mut st, 2_100), Some("workStarts"));
        assert_eq!(st.phase, CoucoudoroPhase::Work);
        assert_eq!(st.round, 2);

        st.phase_end_epoch_ms = Some(3_000);
        assert_eq!(advance_due(&mut st, 3_100), Some("breakStarts"));
        assert_eq!(st.phase, CoucoudoroPhase::LongBreak);

        st.phase_end_epoch_ms = Some(4_000);
        assert_eq!(advance_due(&mut st, 4_100), Some("workStarts"));
        assert_eq!(st.phase, CoucoudoroPhase::Work);
        assert_eq!(st.round, 1);
    }
}

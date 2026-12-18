// Antigravity plan usage (`agy --print /usage`, >= 1.1.11).
//
// Verified stdout fixture:
//   Quota:
//   Gemini Models  Weekly Limit Remaining     80%   2026-12-09 17:58 IST
//   Gemini Models  Five Hour Limit Remaining  100%  2026-12-04 02:36 IST
//
// CRITICAL: `agy` reports Remaining % (100% = unused, 0% = exhausted).
// We expose both `remainingPercent` and `usedPercent = 100.0 - remainingPercent`
// so depletion colors and gauges match Coucou's meters.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{self, AtomicBool};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::{platform, terminal, Shared};

const TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_secs(600);
const MAX_OUTPUT: usize = 256 * 1024;

static BUSY: AtomicBool = AtomicBool::new(false);
static POLLER_STARTED: AtomicBool = AtomicBool::new(false);

struct NotBusy;
impl Drop for NotBusy {
    fn drop(&mut self) {
        BUSY.store(false, atomic::Ordering::Release);
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityWindow {
    pub group: String,
    pub remaining_percent: f64,
    pub used_percent: f64,
    pub reset_text: String,
    pub resets_at: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityUsage {
    pub five_hour: Option<AntigravityWindow>,
    pub seven_day: Option<AntigravityWindow>,
    pub windows: Vec<AntigravityWindow>,
    pub updated_at: f64,
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

/// Strips CSI (`ESC [ ...`) and OSC (`ESC ] ... BEL/ST`) ANSI escape sequences.
pub fn strip_ansi(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
                for ch in chars.by_ref() {
                    if ('@'..='~').contains(&ch) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(ch) = chars.next() {
                    if ch == '\x07' {
                        break;
                    }
                    if ch == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Parses `YYYY-MM-DD HH:MM [TZ]` into Unix epoch milliseconds.
pub fn parse_reset_epoch_ms(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.len() < 2 {
        return None;
    }
    let date: Vec<&str> = parts[0].split('-').collect();
    let time: Vec<&str> = parts[1].split(':').collect();
    if date.len() != 3 || time.len() < 2 {
        return None;
    }
    let year: i64 = date[0].parse().ok()?;
    let month: i64 = date[1].parse().ok()?;
    let day: i64 = date[2].parse().ok()?;
    let hour: i64 = time[0].parse().ok()?;
    let min: i64 = time[1].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 {
        return None;
    }

    // Howard Hinnant's civil-from-days inverse (days since 1970-01-01).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = month;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let naive_secs = days * 86_400 + hour * 3_600 + min * 60;

    let offset_mins: i64 = match parts.get(2).map(|s| s.to_ascii_uppercase()).as_deref() {
        Some("UTC") | Some("GMT") | Some("Z") => 0,
        Some("IST") => 330,
        Some("CET") => 60,
        Some("CEST") => 120,
        Some("EST") => -300,
        Some("EDT") => -240,
        Some("CST") => -360,
        Some("CDT") => -300,
        Some("PST") => -480,
        Some("PDT") => -420,
        Some("JST") | Some("KST") => 540,
        Some("SGT") | Some("HKT") => 480,
        Some(tz) => parse_numeric_offset_mins(tz).unwrap_or(0),
        None => 0,
    };
    Some(((naive_secs - offset_mins * 60) as f64) * 1000.0)
}

fn parse_numeric_offset_mins(tz: &str) -> Option<i64> {
    let s = tz.strip_prefix("UTC").or_else(|| tz.strip_prefix("GMT")).unwrap_or(tz);
    let (sign, rest) = if let Some(r) = s.strip_prefix('+') {
        (1, r)
    } else if let Some(r) = s.strip_prefix('-') {
        (-1, r)
    } else {
        return None;
    };
    let (hh, mm) = if let Some((h, m)) = rest.split_once(':') {
        (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?)
    } else if rest.len() == 4 {
        (rest[..2].parse::<i64>().ok()?, rest[2..].parse::<i64>().ok()?)
    } else if rest.len() <= 2 {
        (rest.parse::<i64>().ok()?, 0)
    } else {
        return None;
    };
    Some(sign * (hh * 60 + mm))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Weekly,
    FiveHour,
}

fn parse_line(line: &str) -> Option<(Kind, AntigravityWindow)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let (kind, marker_idx, marker_len) = if let Some(idx) = lower.find("weekly") {
        let rest = lower[idx..].trim_start();
        if !rest.contains("limit remaining") {
            return None;
        }
        let end_rel = lower[idx..].find("limit remaining")? + "limit remaining".len();
        (Kind::Weekly, idx, end_rel)
    } else if let Some(idx) = lower.find("five") {
        let sub = &lower[idx..];
        let hour_rel = sub.find("hour")?;
        if !sub[..hour_rel].chars().all(|c| c.is_ascii_alphabetic() || c.is_whitespace()) {
            return None;
        }
        let lr_rel = sub.find("limit remaining")?;
        (Kind::FiveHour, idx, lr_rel + "limit remaining".len())
    } else {
        return None;
    };

    let group = trimmed[..marker_idx].trim().to_string();
    let tail = trimmed[marker_idx + marker_len..].trim();
    let pct_idx = tail.find('%')?;
    let pct_token = tail[..pct_idx].trim().split_whitespace().last()?;
    let remaining_raw: f64 = pct_token.parse().ok()?;
    if !(0.0..=100.0).contains(&remaining_raw) {
        return None;
    }
    let remaining_percent = remaining_raw.clamp(0.0, 100.0);
    let used_percent = (100.0 - remaining_percent).clamp(0.0, 100.0);
    let reset_text = tail[pct_idx + 1..].trim().to_string();
    let resets_at = parse_reset_epoch_ms(&reset_text);

    Some((
        kind,
        AntigravityWindow {
            group,
            remaining_percent,
            used_percent,
            reset_text,
            resets_at,
        },
    ))
}

/// Parses stdout from `agy --print /usage`.
pub fn parse_usage(raw: &str, now_ms: f64) -> Option<AntigravityUsage> {
    let clean = strip_ansi(raw);
    let mut five_hour: Option<AntigravityWindow> = None;
    let mut seven_day: Option<AntigravityWindow> = None;
    let mut windows = Vec::new();

    for line in clean.lines() {
        let Some((kind, win)) = parse_line(line) else {
            continue;
        };
        match kind {
            Kind::FiveHour => {
                if five_hour.as_ref().is_none_or(|cur| win.used_percent > cur.used_percent) {
                    five_hour = Some(win.clone());
                }
            }
            Kind::Weekly => {
                if seven_day.as_ref().is_none_or(|cur| win.used_percent > cur.used_percent) {
                    seven_day = Some(win.clone());
                }
            }
        }
        windows.push(win);
    }

    if windows.is_empty() {
        return None;
    }
    Some(AntigravityUsage {
        five_hour,
        seven_day,
        windows,
        updated_at: now_ms,
    })
}

/// Executes `agy --print /usage` silently with a 10 s timeout.
pub fn read() -> Option<AntigravityUsage> {
    if crate::integrations::PAUSED.load(atomic::Ordering::Relaxed) {
        return None;
    }
    if BUSY.swap(true, atomic::Ordering::AcqRel) {
        return None;
    }
    let _busy = NotBusy;

    let exe = terminal::agents::resolve_binary("agy")?;
    let mut cmd = Command::new(&exe);
    cmd.args(["--print", "/usage"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    platform::no_console(&mut cmd);
    let mut child = cmd.spawn().ok()?;

    let stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take(MAX_OUTPUT as u64).read_to_end(&mut buf);
        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
    });

    let output = rx.recv_timeout(TIMEOUT).ok();
    #[cfg(windows)]
    if output.is_none() {
        let mut kill = Command::new("taskkill");
        kill.args(["/T", "/F", "/PID", &child.id().to_string()]);
        platform::no_console(&mut kill);
        let _ = kill.status();
    }
    let _ = child.kill();
    let _ = child.wait();
    output.and_then(|s| parse_usage(&s, now_ms()))
}

#[tauri::command]
pub async fn antigravity_plan_usage() -> Option<AntigravityUsage> {
    tauri::async_runtime::spawn_blocking(read).await.ok().flatten()
}

/// Starts the 600 s background poller (idempotent; only polls when enabled and user is active).
pub fn start_poller(app: AppHandle) {
    if POLLER_STARTED.swap(true, atomic::Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        loop {
            let enabled = app
                .try_state::<Shared>()
                .map(|s| s.settings.lock().unwrap().show_antigravity_plan_in_notch)
                .unwrap_or(false);
            let active_user = crate::system::stats::user_idle_seconds() <= 300;
            if enabled && active_user && !crate::integrations::PAUSED.load(atomic::Ordering::Relaxed) {
                if let Ok(Some(usage)) = tauri::async_runtime::spawn_blocking(read).await {
                    let _ = app.emit("antigravity-plan-usage", usage);
                }
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = "\
Quota:
Gemini Models  Weekly Limit Remaining     80%   2026-12-09 17:58 IST
Gemini Models  Five Hour Limit Remaining  100%  2026-12-04 02:36 IST
";

    #[test]
    fn parses_verified_agy_usage_fixture_and_inverts_remaining_to_used() {
        let u = parse_usage(FIXTURE, 1_700_000_000_000.0).expect("fixture must parse");
        let week = u.seven_day.expect("weekly window");
        assert_eq!(week.group, "Gemini Models");
        assert_eq!(week.remaining_percent, 80.0);
        assert_eq!(week.used_percent, 20.0);
        assert_eq!(week.reset_text, "2026-12-09 17:58 IST");
        assert!(week.resets_at.is_some());

        let fh = u.five_hour.expect("five-hour window");
        assert_eq!(fh.remaining_percent, 100.0);
        assert_eq!(fh.used_percent, 0.0);
        assert_eq!(fh.reset_text, "2026-12-04 02:36 IST");
    }

    #[test]
    fn parses_zero_hundred_and_ansi_wrapped_output() {
        let ansi = "\x1b[1mQuota:\x1b[0m\n\
            \x1b[36mClaude Models\x1b[0m  Weekly Limit Remaining     \x1b[31m0%\x1b[0m   2026-12-10 00:00 UTC\n\
            \x1b[36mClaude Models\x1b[0m  Five Hour Limit Remaining  \x1b[32m100%\x1b[0m  2026-12-04 05:00 UTC\n";
        let u = parse_usage(ansi, 42.0).expect("ansi output must parse");
        assert_eq!(u.seven_day.as_ref().unwrap().group, "Claude Models");
        assert_eq!(u.seven_day.as_ref().unwrap().remaining_percent, 0.0);
        assert_eq!(u.seven_day.as_ref().unwrap().used_percent, 100.0);
        assert_eq!(u.five_hour.as_ref().unwrap().remaining_percent, 100.0);
        assert_eq!(u.five_hour.as_ref().unwrap().used_percent, 0.0);
    }

    #[test]
    fn invalid_or_empty_output_returns_none() {
        assert!(parse_usage("", 0.0).is_none());
        assert!(parse_usage("Quota:\nNot signed in\n", 0.0).is_none());
        assert!(parse_usage("Gemini Models Weekly Limit Remaining 150% 2026-12-09 17:58 IST", 0.0).is_none());
    }
}

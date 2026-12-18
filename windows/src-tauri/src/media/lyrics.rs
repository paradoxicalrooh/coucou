// Synced LRC & Enhanced LRC (<mm:ss.xx>word) parser + lrclib.net fetcher & cache.

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2_like::hex_key;

use crate::platform;

mod sha2_like {
    pub fn hex_key(artist: &str, title: &str) -> String {
        // Stable FNV-1a 64-bit key for local cache filenames (no external crate needed).
        let mut h: u64 = 0xcbf29ce484222325;
        for b in artist.to_lowercase().as_bytes().iter().chain(b"\0").chain(title.to_lowercase().as_bytes()) {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        format!("{h:016x}")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LyricWord {
    pub time_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
    pub words: Vec<LyricWord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackLyrics {
    pub track_key: String,
    pub lines: Vec<LyricLine>,
    pub has_word_timings: bool,
    pub plain_lyrics: Option<String>,
}

/// Parses `[mm:ss.xx]` / `[mm:ss.xxx]` / `[mm:ss]` into milliseconds.
pub fn parse_timestamp_ms(inner: &str) -> Option<u64> {
    let (mins_s, rest) = inner.trim().split_once(':')?;
    let mins: u64 = mins_s.parse().ok()?;
    let (secs_s, frac_s) = match rest.split_once('.') {
        Some((s, f)) => (s, Some(f)),
        None => (rest, None),
    };
    let secs: u64 = secs_s.parse().ok()?;
    let frac_ms: u64 = match frac_s {
        None => 0,
        Some(f) => {
            let digits: String = f.chars().take(3).collect();
            let val: u64 = digits.parse().ok()?;
            match digits.len() {
                1 => val * 100,
                2 => val * 10,
                3 => val,
                _ => 0,
            }
        }
    };
    Some((mins * 60 + secs) * 1000 + frac_ms)
}

/// Parses enhanced word timings `<mm:ss.xx>word` inside an LRC line body.
fn parse_words(body: &str) -> Vec<LyricWord> {
    let mut words = Vec::new();
    let mut rest = body;
    while let Some(open) = rest.find('<') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('>') else {
            break;
        };
        let ts_str = &after_open[..close];
        if let Some(ts) = parse_timestamp_ms(ts_str) {
            let after_close = &after_open[close + 1..];
            let next_tag = after_close.find('<').unwrap_or(after_close.len());
            let chunk = &after_close[..next_tag];
            if !chunk.is_empty() {
                words.push(LyricWord {
                    time_ms: ts,
                    text: chunk.to_string(),
                });
            }
            rest = &after_close[next_tag..];
        } else {
            rest = &after_open[close + 1..];
        }
    }
    words
}

/// Parses LRC (and enhanced word-timed LRC) into sorted `LyricLine`s.
pub fn parse_lrc(lrc: &str) -> (Vec<LyricLine>, bool) {
    let mut lines = Vec::new();
    let mut has_word_timings = false;

    for raw_line in lrc.lines() {
        let mut s = raw_line.trim();
        let mut timestamps = Vec::new();
        while s.starts_with('[') {
            let Some(end) = s.find(']') else { break };
            let tag = &s[1..end];
            if let Some(ts) = parse_timestamp_ms(tag) {
                timestamps.push(ts);
                s = &s[end + 1..];
            } else {
                // Metadata tag like [ar:...], [ti:...] -> skip whole line.
                timestamps.clear();
                break;
            }
        }
        if timestamps.is_empty() {
            continue;
        }
        let body = s.trim();
        if body.is_empty() {
            continue;
        }
        let words = parse_words(body);
        let plain_text = if words.is_empty() {
            body.to_string()
        } else {
            has_word_timings = true;
            words.iter().map(|w| w.text.as_str()).collect::<String>().trim().to_string()
        };
        for ts in timestamps {
            lines.push(LyricLine {
                time_ms: ts,
                text: plain_text.clone(),
                words: words.clone(),
            });
        }
    }

    lines.sort_by_key(|l| l.time_ms);
    (lines, has_word_timings)
}

fn cache_path(track_key: &str) -> PathBuf {
    platform::local_dir().join("lyrics").join(format!("{track_key}.json"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibResponse {
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
}

#[tauri::command]
pub async fn get_track_lyrics(
    artist: String,
    title: String,
    album: Option<String>,
    duration_secs: Option<f64>,
) -> Option<TrackLyrics> {
    let title = title.trim().to_string();
    let artist = artist.trim().to_string();
    if title.is_empty() {
        return None;
    }
    let track_key = hex_key(&artist, &title);
    let path = cache_path(&track_key);
    if let Ok(bytes) = std::fs::read(&path) {
        if let Ok(cached) = serde_json::from_slice::<TrackLyrics>(&bytes) {
            return Some(cached);
        }
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .user_agent("Coucou-Windows/0.6")
        .build()
        .ok()?;
    let mut req = client
        .get("https://lrclib.net/api/get")
        .query(&[("track_name", title.as_str()), ("artist_name", artist.as_str())]);
    if let Some(alb) = album.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
        req = req.query(&[("album_name", alb)]);
    }
    if let Some(dur) = duration_secs.filter(|d| *d > 1.0) {
        req = req.query(&[("duration", dur.round().to_string())]);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: LrcLibResponse = resp.json().await.ok()?;
    let (lines, has_word_timings) = body
        .synced_lyrics
        .as_deref()
        .map(parse_lrc)
        .unwrap_or_default();
    if lines.is_empty() && body.plain_lyrics.as_deref().map(str::trim).unwrap_or("").is_empty() {
        return None;
    }
    let result = TrackLyrics {
        track_key,
        lines,
        has_word_timings,
        plain_lyrics: body.plain_lyrics,
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_vec(&result) {
        let _ = std::fs::write(&path, json);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_and_enhanced_word_timed_lrc() {
        let sample = "\
[ar:Daft Punk]
[ti:Get Lucky]
[00:12.50]<00:12.50>Like <00:12.90>the <00:13.20>legend <00:13.80>of the phoenix
[00:16.00]All ends with beginnings
";
        let (lines, word_timed) = parse_lrc(sample);
        assert!(word_timed);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].time_ms, 12_500);
        assert_eq!(lines[0].text, "Like the legend of the phoenix");
        assert_eq!(lines[0].words.len(), 4);
        assert_eq!(lines[0].words[1].time_ms, 12_900);
        assert_eq!(lines[0].words[1].text, "the ");
        assert_eq!(lines[1].time_ms, 16_000);
        assert!(lines[1].words.is_empty());
    }

    #[test]
    fn handles_multi_timestamp_lines_and_sorts() {
        let sample = "[00:30.00][00:10.00]Chorus line\n[00:20.00]Verse line\n";
        let (lines, word_timed) = parse_lrc(sample);
        assert!(!word_timed);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].time_ms, 10_000);
        assert_eq!(lines[1].time_ms, 20_000);
        assert_eq!(lines[2].time_ms, 30_000);
    }
}

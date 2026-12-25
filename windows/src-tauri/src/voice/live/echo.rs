//! Speaker-to-microphone echo gate ported from DeskDive (`src/models/brain/echo.rs`),
//! synchronized directly to `AudioOut`'s actual consumed 24 kHz sample cursor
//! (zero wall-clock drift).
//!
//! During playback + a 150 ms echo tail, microphone chunks are suppressed unless
//! near-end speech exceeds 1.5x speaker RMS (2.25x power), preserving barge-in while
//! preventing speaker feedback loops and phantom foreign-script transcriptions.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

const ECHO_TAIL: Duration = Duration::from_millis(150);
const VOICE_HOLD: Duration = Duration::from_millis(400);
const SILENCE_POWER: f64 = 64.0 * 64.0;
const MAX_CHUNKS: usize = 1024;

#[derive(Default)]
pub struct EchoGate {
    voice_until: Option<Instant>,
    cursor_chunks: VecDeque<CursorChunk>,
    enqueued_24k: u64,
    last_audible_at: Option<Instant>,
    last_audible_power: f64,
}

struct CursorChunk {
    start: u64,
    end: u64,
    power: f64,
}

fn power_i16(pcm: &[i16]) -> f64 {
    pcm.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / pcm.len().max(1) as f64
}

fn power_f32_as_i16(samples: &[f32]) -> f64 {
    samples
        .iter()
        .map(|&s| {
            let v = f64::from(s.clamp(-1.0, 1.0)) * 32767.0;
            v * v
        })
        .sum::<f64>()
        / samples.len().max(1) as f64
}

impl EchoGate {
    /// Record raw little-endian PCM16 @ 24 kHz mono speaker output chunks synced
    /// to `AudioOut`'s actual consumed sample cursor (zero wall-clock drift).
    pub fn speaker_pcm16_24k_cursor(&mut self, bytes: &[u8]) {
        if bytes.len() < 2 {
            return;
        }
        let samples: Vec<i16> = bytes
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        let len = samples.len() as u64;
        let start = self.enqueued_24k;
        let end = start + len;
        self.enqueued_24k = end;
        let chunk_power = power_i16(&samples);
        if chunk_power < SILENCE_POWER {
            return;
        }
        if self.cursor_chunks.len() >= MAX_CHUNKS {
            if let Some(last) = self.cursor_chunks.back_mut() {
                last.end = end;
                last.power = last.power.max(chunk_power);
                return;
            }
        }
        self.cursor_chunks.push_back(CursorChunk {
            start,
            end,
            power: chunk_power,
        });
    }

    fn cursor_speaker_power(&mut self, consumed_24k: u64, now: Instant) -> f64 {
        while self
            .cursor_chunks
            .front()
            .is_some_and(|c| consumed_24k >= c.end)
        {
            if let Some(done) = self.cursor_chunks.pop_front() {
                self.last_audible_at = Some(now);
                self.last_audible_power = done.power;
            }
        }
        let active = self
            .cursor_chunks
            .iter()
            .take_while(|c| c.start <= consumed_24k)
            .map(|c| c.power)
            .fold(0.0, f64::max);
        if active >= SILENCE_POWER {
            self.last_audible_at = Some(now);
            self.last_audible_power = active;
            return active;
        }
        if self
            .last_audible_at
            .is_some_and(|t| now.saturating_duration_since(t) < ECHO_TAIL)
        {
            return self.last_audible_power;
        }
        0.0
    }

    /// Returns true when the microphone chunk should be uploaded to Live,
    /// using the speaker callback's actual consumed 24 kHz sample position.
    pub fn allow_mic_f32_cursor(&mut self, samples: &[f32], consumed_24k: u64) -> bool {
        self.allow_mic_f32_cursor_at(samples, consumed_24k, Instant::now())
    }

    fn allow_mic_f32_cursor_at(
        &mut self,
        samples: &[f32],
        consumed_24k: u64,
        now: Instant,
    ) -> bool {
        let speaker = self.cursor_speaker_power(consumed_24k, now);
        if speaker < SILENCE_POWER {
            return true;
        }
        // Require a distinct near-end signal (1.5x speaker RMS = 2.25x power) during playback.
        let mic_power = power_f32_as_i16(samples);
        if mic_power > speaker * 2.25 {
            self.voice_until = Some(now + VOICE_HOLD);
            return true;
        }
        false
    }

    pub fn interrupted(&mut self) {
        self.voice_until = None;
        self.cursor_chunks.clear();
        self.enqueued_24k = 0;
        self.last_audible_at = None;
        self.last_audible_power = 0.0;
    }

    #[cfg(test)]
    fn allows_activity_at(&mut self, consumed_24k: u64, now: Instant) -> bool {
        self.cursor_speaker_power(consumed_24k, now) < SILENCE_POWER
            || self.voice_until.is_some_and(|end| now < end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm_bytes(sample: i16, count: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(count * 2);
        for _ in 0..count {
            out.extend_from_slice(&sample.to_le_bytes());
        }
        out
    }

    #[test]
    fn queued_playback_and_tail_expire_cleanly() {
        let t0 = Instant::now();
        let mut gate = EchoGate::default();
        gate.speaker_pcm16_24k_cursor(&pcm_bytes(0, 2400)); // 0..2400 silent
        gate.speaker_pcm16_24k_cursor(&pcm_bytes(1024, 4800)); // 2400..7200 audible
        let quiet = vec![512.0 / 32767.0; 320];
        assert!(gate.allow_mic_f32_cursor_at(&quiet, 100, t0));
        assert!(!gate.allow_mic_f32_cursor_at(&quiet, 2500, t0));
        // Chunk finishes consuming 7200 at t0: tail holds for 150 ms, expires by t0 + 160 ms.
        assert!(!gate.allows_activity_at(7200, t0));
        assert!(!gate.allows_activity_at(7200, t0 + Duration::from_millis(100)));
        assert!(gate.allow_mic_f32_cursor_at(&quiet, 7200, t0 + Duration::from_millis(160)));
        assert!(gate.allows_activity_at(7200, t0 + Duration::from_millis(160)));
    }

    #[test]
    fn barge_in_passes_above_power_threshold() {
        let t0 = Instant::now();
        let mut gate = EchoGate::default();
        gate.speaker_pcm16_24k_cursor(&pcm_bytes(1000, 4800));
        let low = vec![1200.0 / 32767.0; 320]; // 1.44M < 2.25M -> blocked
        let loud = vec![1600.0 / 32767.0; 320]; // 2.56M > 2.25M -> allowed
        assert!(!gate.allow_mic_f32_cursor_at(&low, 100, t0));
        assert!(gate.allow_mic_f32_cursor_at(&loud, 100, t0));
    }

    #[test]
    fn speaker_playback_queue_stays_bounded() {
        let t0 = Instant::now();
        let mut gate = EchoGate::default();
        let chunk = pcm_bytes(1024, 480);
        for _ in 0..(MAX_CHUNKS + 40) {
            gate.speaker_pcm16_24k_cursor(&chunk);
        }
        assert!(gate.cursor_chunks.len() <= MAX_CHUNKS);
        assert!(!gate.allows_activity_at(0, t0));
    }

    #[test]
    fn interrupted_clears_echo_suppression_immediately() {
        let t0 = Instant::now();
        let mut gate = EchoGate::default();
        gate.speaker_pcm16_24k_cursor(&pcm_bytes(2000, 4800));
        let quiet = vec![512.0 / 32767.0; 320];
        assert!(!gate.allow_mic_f32_cursor_at(&quiet, 100, t0));
        gate.interrupted();
        assert!(gate.allow_mic_f32_cursor_at(&quiet, 0, t0));
    }
}

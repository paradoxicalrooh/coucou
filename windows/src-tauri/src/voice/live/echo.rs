//! Speaker-to-microphone echo gate ported from DeskDive (`src/models/brain/echo.rs`).
//!
//! Tracks queued 24 kHz playback chunk timestamps and mean-square energy (never recording
//! audio). During playback + a 150 ms echo tail, microphone chunks are suppressed unless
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
    playback: VecDeque<Chunk>,
    tail_end: Option<Instant>,
    voice_until: Option<Instant>,
}

struct Chunk {
    start: Instant,
    end: Instant,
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
    /// Record raw little-endian PCM16 @ 24 kHz mono speaker output chunks.
    pub fn speaker_pcm16_24k(&mut self, bytes: &[u8]) {
        if bytes.len() < 2 {
            return;
        }
        let samples: Vec<i16> = bytes
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        self.speaker(&samples);
    }

    pub fn speaker(&mut self, pcm: &[i16]) {
        self.speaker_at(pcm, Instant::now());
    }

    pub fn speaker_at(&mut self, pcm: &[i16], now: Instant) {
        self.expire(now);
        let duration = Duration::from_secs_f64(pcm.len() as f64 / 24_000.0);
        let start = self.tail_end.map_or(now, |end| end.max(now));
        let end = start + duration;
        self.tail_end = Some(end);
        let chunk_power = power_i16(pcm);
        if chunk_power < SILENCE_POWER {
            return;
        }
        if self.playback.len() >= MAX_CHUNKS {
            if let Some(last) = self.playback.back_mut() {
                last.end = end;
                last.power = last.power.max(chunk_power);
                return;
            }
        }
        self.playback.push_back(Chunk {
            start,
            end,
            power: chunk_power,
        });
    }

    fn expire(&mut self, now: Instant) {
        while self
            .playback
            .front()
            .is_some_and(|c| now >= c.end + ECHO_TAIL)
        {
            self.playback.pop_front();
        }
    }

    fn speaker_power(&mut self, now: Instant) -> f64 {
        self.expire(now);
        self.playback
            .iter()
            .take_while(|chunk| chunk.start <= now)
            .map(|c| c.power)
            .fold(0.0, f64::max)
    }

    /// Returns true when the microphone chunk should be uploaded to Live.
    pub fn allow_mic_f32(&mut self, samples: &[f32]) -> bool {
        self.allow_mic_power(power_f32_as_i16(samples), Instant::now())
    }

    #[cfg(test)]
    pub fn microphone_at(&mut self, pcm: &[i16], now: Instant) -> bool {
        self.allow_mic_power(power_i16(pcm), now)
    }

    fn allow_mic_power(&mut self, mic_power: f64, now: Instant) -> bool {
        let speaker = self.speaker_power(now);
        if speaker < SILENCE_POWER {
            return true;
        }
        // Require a distinct near-end signal (1.5x speaker RMS = 2.25x power) during playback.
        if mic_power > speaker * 2.25 {
            self.voice_until = Some(now + VOICE_HOLD);
            return true;
        }
        false
    }

    pub fn interrupted(&mut self) {
        self.playback.clear();
        self.tail_end = None;
        self.voice_until = None;
    }

    #[cfg(test)]
    pub fn allows_activity_at(&mut self, now: Instant) -> bool {
        self.speaker_power(now) < SILENCE_POWER || self.voice_until.is_some_and(|end| now < end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_playback_and_tail_expire_cleanly() {
        let t0 = Instant::now();
        let mut gate = EchoGate::default();
        gate.speaker_at(&[0; 2400], t0); // 100 ms silence
        gate.speaker_at(&[1024; 4800], t0); // 200 ms audible (100..300 ms)
        assert!(gate.microphone_at(&[512; 320], t0));
        assert!(!gate.microphone_at(&[512; 320], t0 + Duration::from_millis(110)));
        assert!(!gate.allows_activity_at(t0 + Duration::from_millis(440)));
        assert!(gate.microphone_at(&[512; 320], t0 + Duration::from_millis(455)));
        assert!(gate.allows_activity_at(t0 + Duration::from_millis(455)));
    }

    #[test]
    fn barge_in_passes_above_power_threshold() {
        let t0 = Instant::now();
        let mut gate = EchoGate::default();
        gate.speaker_at(&[1000; 4800], t0);
        // 1200^2 = 1.44M < 2.25M -> blocked
        assert!(!gate.microphone_at(&[1200; 320], t0 + Duration::from_millis(10)));
        // 1600^2 = 2.56M > 2.25M -> allowed (barge-in)
        assert!(gate.microphone_at(&[1600; 320], t0 + Duration::from_millis(10)));
    }

    #[test]
    fn speaker_playback_queue_stays_bounded() {
        let t0 = Instant::now();
        let mut gate = EchoGate::default();
        for _ in 0..(MAX_CHUNKS + 40) {
            gate.speaker_at(&[1024; 480], t0);
        }
        assert!(gate.playback.len() <= MAX_CHUNKS);
        assert!(!gate.allows_activity_at(t0));
    }

    #[test]
    fn interrupted_clears_echo_suppression_immediately() {
        let t0 = Instant::now();
        let mut gate = EchoGate::default();
        gate.speaker_at(&[2000; 4800], t0);
        assert!(!gate.microphone_at(&[512; 320], t0 + Duration::from_millis(20)));
        gate.interrupted();
        assert!(gate.microphone_at(&[512; 320], t0 + Duration::from_millis(25)));
    }
}

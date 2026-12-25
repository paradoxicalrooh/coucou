//! Lock-free 24 kHz mono PCM output stream for Live voice engines, aligned with
//! DeskDive (`src/audio/native.rs`):
//! - Bounded `tokio::sync::mpsc` packet queue (no `Mutex` in the `cpal` callback).
//! - Persistent `Converter(24_000, device_rate)` kept across packet boundaries
//!   so there are zero phase clicks or robotic buzz at chunk edges.
//! - Atomic `generation` counter for instant barge-in / pause flushing.
//! - Atomic `consumed_24k` counter reflecting real speaker consumption for `EchoGate`.
//! - Ignores `cpal::ErrorKind::Xrun` (zero disk logging inside the real-time callback).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample, StreamConfig};
use tokio::sync::mpsc;

use crate::speech::audio::Converter;

pub const LIVE_OUT_RATE: u32 = 24_000;
const PACKET_SAMPLES_24K: usize = 480; // 20 ms @ 24 kHz
const QUEUE_DEPTH: usize = 1500; // ~30 s buffered (~1.44 MB i16) — prevents Gemini burst drops

struct Packet {
    gen: u64,
    source: Vec<i16>,
}

#[derive(Default)]
struct SharedState {
    generation: AtomicU64,
    pending_packets: AtomicUsize,
    consumed_24k: AtomicU64,
    drain_until_us: AtomicU64,
    drain_gen: AtomicU64,
}

impl SharedState {
    fn now_us(epoch: Instant) -> u64 {
        epoch.elapsed().as_micros() as u64
    }
}

pub struct AudioOut {
    tx: mpsc::Sender<Packet>,
    state: Arc<SharedState>,
    epoch: Instant,
    _stream: cpal::Stream,
}

impl AudioOut {
    pub fn open() -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| "no audio output device available".to_string())?;
        let supported = device
            .default_output_config()
            .map_err(|e| format!("output config: {e}"))?;
        let device_rate = supported.sample_rate();
        let format = supported.sample_format();
        let config: StreamConfig = supported.into();

        let (tx, rx) = mpsc::channel::<Packet>(QUEUE_DEPTH);
        let state = Arc::new(SharedState::default());
        let epoch = Instant::now();

        let err_cb = |err: cpal::Error| {
            // Never perform disk logging inside the real-time audio callback.
            let _ = err.kind() == cpal::ErrorKind::Xrun;
        };
        let stream = match format {
            cpal::SampleFormat::F32 => device.build_output_stream(
                config,
                renderer::<f32>(config, rx, state.clone(), epoch),
                err_cb,
                None,
            ),
            cpal::SampleFormat::F64 => device.build_output_stream(
                config,
                renderer::<f64>(config, rx, state.clone(), epoch),
                err_cb,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_output_stream(
                config,
                renderer::<i16>(config, rx, state.clone(), epoch),
                err_cb,
                None,
            ),
            cpal::SampleFormat::I24 => device.build_output_stream(
                config,
                renderer::<cpal::I24>(config, rx, state.clone(), epoch),
                err_cb,
                None,
            ),
            cpal::SampleFormat::I32 => device.build_output_stream(
                config,
                renderer::<i32>(config, rx, state.clone(), epoch),
                err_cb,
                None,
            ),
            cpal::SampleFormat::U16 => device.build_output_stream(
                config,
                renderer::<u16>(config, rx, state.clone(), epoch),
                err_cb,
                None,
            ),
            other => return Err(format!("unsupported output format {other:?}")),
        }
        .map_err(|e| format!("output stream build: {e}"))?;

        stream.play().map_err(|e| format!("output stream play: {e}"))?;
        crate::log::line(format!(
            "voice live: speaker ready ({device_rate} Hz, {format:?}, {} ch)",
            config.channels
        ));
        Ok(Self {
            tx,
            state,
            epoch,
            _stream: stream,
        })
    }

    /// Enqueues raw little-endian PCM16 @ 24 kHz mono samples in 20 ms packets.
    /// Non-blocking: drops excess only if queue (> 5 s) is completely saturated.
    pub fn push_pcm16_24k(&self, bytes: &[u8]) {
        if bytes.len() < 2 {
            return;
        }
        let gen = self.state.generation.load(Ordering::Acquire);
        let samples: Vec<i16> = bytes
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        for chunk in samples.chunks(PACKET_SAMPLES_24K) {
            if self.state.generation.load(Ordering::Acquire) != gen {
                return;
            }
            let pkt = Packet {
                gen,
                source: chunk.to_vec(),
            };
            self.state.pending_packets.fetch_add(1, Ordering::Release);
            if self.tx.try_send(pkt).is_err() {
                let _ = self
                    .state
                    .pending_packets
                    .try_update(Ordering::AcqRel, Ordering::Acquire, |n| Some(n.saturating_sub(1)));
                crate::log::line("voice live audio out: queue full, dropped packet");
                return;
            }
        }
    }

    /// Instantly invalidates all queued and in-flight audio on barge-in, pause, or mute.
    pub fn clear(&self) {
        let next = self.state.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.state.drain_gen.store(next, Ordering::Release);
        self.state.drain_until_us.store(0, Ordering::Release);
        self.state.pending_packets.store(0, Ordering::Release);
        self.state.consumed_24k.store(0, Ordering::Release);
    }

    /// Exact number of 24 kHz source samples consumed by the speaker callback
    /// since the last `clear()`.
    pub fn consumed_24k(&self) -> u64 {
        self.state.consumed_24k.load(Ordering::Acquire)
    }

    /// True while audio for the current generation is queued or still draining.
    pub fn is_playing(&self) -> bool {
        let gen = self.state.generation.load(Ordering::Acquire);
        let pending = self.state.pending_packets.load(Ordering::Acquire);
        let draining = self.state.drain_gen.load(Ordering::Acquire) == gen
            && SharedState::now_us(self.epoch) < self.state.drain_until_us.load(Ordering::Acquire);
        pending > 0 || draining
    }
}

fn dec_pending(state: &SharedState) {
    let _ = state
        .pending_packets
        .try_update(Ordering::AcqRel, Ordering::Acquire, |n| Some(n.saturating_sub(1)));
}

/// Lock-free output callback renderer with persistent `Converter(24_000, device_rate)`.
/// Zero heap allocations once warmed up and zero phase resets across packet boundaries.
fn renderer<T: SizedSample + FromSample<f32>>(
    config: StreamConfig,
    mut rx: mpsc::Receiver<Packet>,
    state: Arc<SharedState>,
    epoch: Instant,
) -> impl FnMut(&mut [T], &cpal::OutputCallbackInfo) + Send + 'static {
    let channels = usize::from(config.channels.max(1));
    let device_rate = config.sample_rate.max(1);
    let mut resample = Converter::new(LIVE_OUT_RATE, device_rate);
    let mut samples = VecDeque::<f32>::with_capacity(device_rate.div_ceil(LIVE_OUT_RATE) as usize + 4);
    let mut current: Option<Packet> = None;
    let mut offset = 0usize;
    let mut local_gen = state.generation.load(Ordering::Acquire);

    move |data: &mut [T], info| {
        let active_gen = state.generation.load(Ordering::Acquire);
        if active_gen != local_gen {
            local_gen = active_gen;
            current = None;
            offset = 0;
            samples.clear();
            resample.reset();
        }

        let mut played_frames = 0u32;
        let mut consumed_src = 0u64;

        'frames: for frame in data.chunks_exact_mut(channels) {
            while samples.is_empty() {
                if current.is_none() {
                    loop {
                        match rx.try_recv() {
                            Ok(pkt) if pkt.gen == active_gen && !pkt.source.is_empty() => {
                                current = Some(pkt);
                                offset = 0;
                                break;
                            }
                            Ok(pkt) => {
                                // Stale packet from an earlier generation (barge-in / pause).
                                if pkt.gen == active_gen {
                                    dec_pending(&state);
                                }
                            }
                            Err(_) => break,
                        }
                    }
                }
                let Some(pkt) = current.as_ref() else {
                    frame.fill(T::from_sample(0.0));
                    continue 'frames;
                };
                let s = pkt.source[offset] as f32 / 32768.0;
                offset += 1;
                consumed_src += 1;
                resample.push(s, |out| samples.push_back(out));
                if offset >= pkt.source.len() {
                    offset = 0;
                    current = None;
                    dec_pending(&state);
                }
            }
            let out = samples.pop_front().unwrap_or(0.0);
            frame.fill(T::from_sample(out));
            played_frames += 1;
        }

        if consumed_src > 0 && state.generation.load(Ordering::Acquire) == active_gen {
            state.consumed_24k.fetch_add(consumed_src, Ordering::Release);
        }
        if played_frames > 0 && state.generation.load(Ordering::Acquire) == active_gen {
            let lead = info
                .timestamp()
                .playback
                .duration_since(info.timestamp().callback);
            let dur = Duration::from_secs_f64(f64::from(played_frames) / f64::from(device_rate));
            let end_us = SharedState::now_us(epoch) + (lead + dur).as_micros() as u64;
            state.drain_gen.store(active_gen, Ordering::Release);
            state.drain_until_us.store(end_us, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_24k(freq: f64, len: usize) -> Vec<i16> {
        (0..len)
            .map(|i| {
                let v = (2.0 * std::f64::consts::PI * freq * i as f64 / LIVE_OUT_RATE as f64).sin() * 0.5;
                (v * 32767.0).round() as i16
            })
            .collect()
    }

    #[test]
    fn renderer_keeps_phase_continuity_across_split_packet_boundaries() {
        let state = Arc::new(SharedState::default());
        let epoch = Instant::now();
        let (tx, rx) = mpsc::channel(8);
        let full = sine_24k(440.0, 960);
        state.pending_packets.store(2, Ordering::Release);
        tx.try_send(Packet { gen: 0, source: full[..480].to_vec() }).unwrap();
        tx.try_send(Packet { gen: 0, source: full[480..].to_vec() }).unwrap();

        let cfg = StreamConfig {
            channels: 1,
            sample_rate: 48_000,
            buffer_size: cpal::BufferSize::Default,
        };
        let mut render = renderer::<f32>(cfg, rx, state.clone(), epoch);
        let info = cpal::OutputCallbackInfo::new(cpal::OutputStreamTimestamp {
            callback: cpal::StreamInstant::ZERO,
            playback: cpal::StreamInstant::ZERO,
        });
        let mut out = vec![0.0f32; 1920];
        render(&mut out, &info);

        assert_eq!(state.pending_packets.load(Ordering::Acquire), 0);
        assert_eq!(state.consumed_24k.load(Ordering::Acquire), 960);

        // Compare split 480+480 rendering bit-for-bit against a single 960-sample packet.
        let state_ref = Arc::new(SharedState::default());
        let (tx_ref, rx_ref) = mpsc::channel(8);
        state_ref.pending_packets.store(1, Ordering::Release);
        tx_ref.try_send(Packet { gen: 0, source: full }).unwrap();
        let mut render_ref = renderer::<f32>(cfg, rx_ref, state_ref, epoch);
        let mut out_ref = vec![0.0f32; 1920];
        render_ref(&mut out_ref, &info);
        assert_eq!(out, out_ref, "split packet rendering diverged from continuous stream");

        // Expected max 440 Hz slope @ 24 kHz is 0.5 * 2π * 440 / 24000 ≈ 0.0576.
        let max_step = out[10..1900]
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(max_step < 0.065, "phase discontinuity detected: max_step={max_step}");
    }

    #[test]
    fn renderer_flushes_stale_generation_immediately_on_barge_in() {
        let state = Arc::new(SharedState::default());
        let epoch = Instant::now();
        let (tx, rx) = mpsc::channel(4);
        state.pending_packets.store(1, Ordering::Release);
        tx.try_send(Packet { gen: 0, source: vec![16_000; 480] }).unwrap();

        let cfg = StreamConfig {
            channels: 2,
            sample_rate: 48_000,
            buffer_size: cpal::BufferSize::Default,
        };
        let mut render = renderer::<f32>(cfg, rx, state.clone(), epoch);
        let info = cpal::OutputCallbackInfo::new(cpal::OutputStreamTimestamp {
            callback: cpal::StreamInstant::ZERO,
            playback: cpal::StreamInstant::ZERO,
        });

        // Simulate barge-in clear before the callback runs.
        state.generation.store(1, Ordering::Release);
        state.pending_packets.store(0, Ordering::Release);
        state.consumed_24k.store(0, Ordering::Release);

        let mut out = vec![1.0f32; 64];
        render(&mut out, &info);
        assert!(out.iter().all(|&s| s == 0.0), "stale generation leaked into output");
        assert_eq!(state.consumed_24k.load(Ordering::Acquire), 0);

        // New generation plays cleanly right after flush.
        state.pending_packets.store(1, Ordering::Release);
        tx.try_send(Packet { gen: 1, source: vec![8_192; 48] }).unwrap();
        let mut out2 = vec![0.0f32; 16];
        render(&mut out2, &info);
        assert!(out2.iter().any(|&s| s.abs() > 0.1));
        assert!(state.consumed_24k.load(Ordering::Acquire) > 0);
    }

    #[test]
    fn queue_accepts_twelve_second_gemini_burst_without_dropping() {
        let (tx, mut rx) = mpsc::channel::<Packet>(QUEUE_DEPTH);
        let twelve_secs_packets = 12 * 50; // 600 × 20 ms packets
        for i in 0..twelve_secs_packets {
            tx.try_send(Packet { gen: 0, source: vec![i as i16; PACKET_SAMPLES_24K] })
                .expect("12 s burst must not overflow AudioOut queue");
        }
        let mut count = 0usize;
        while rx.try_recv().is_ok() {
            count += 1;
        }
        assert_eq!(count, twelve_secs_packets);
    }
}

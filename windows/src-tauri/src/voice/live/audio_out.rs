//! Low-latency 24 kHz mono PCM ring-buffer output stream for Live voice engines,
//! with instant `clear()` support for true barge-in interruption.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

pub const LIVE_OUT_RATE: u32 = 24_000;

pub struct AudioOut {
    buffer: Arc<Mutex<VecDeque<f32>>>,
    _stream: cpal::Stream,
    device_rate: u32,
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
        let channels = supported.channels().max(1) as usize;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();

        let buffer = Arc::new(Mutex::new(VecDeque::<f32>::with_capacity(LIVE_OUT_RATE as usize * 4)));
        let buf_cb = buffer.clone();

        let err_cb = |err| crate::log::line(format!("voice live audio out: {err}"));
        let stream = match format {
            cpal::SampleFormat::F32 => device.build_output_stream(
                config,
                move |data: &mut [f32], _| {
                    let mut q = buf_cb.lock().unwrap();
                    for frame in data.chunks_mut(channels) {
                        let sample = q.pop_front().unwrap_or(0.0);
                        for ch in frame {
                            *ch = sample;
                        }
                    }
                },
                err_cb,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_output_stream(
                config,
                move |data: &mut [i16], _| {
                    let mut q = buf_cb.lock().unwrap();
                    for frame in data.chunks_mut(channels) {
                        let sample = (q.pop_front().unwrap_or(0.0).clamp(-1.0, 1.0) * 32767.0) as i16;
                        for ch in frame {
                            *ch = sample;
                        }
                    }
                },
                err_cb,
                None,
            ),
            cpal::SampleFormat::U16 => device.build_output_stream(
                config,
                move |data: &mut [u16], _| {
                    let mut q = buf_cb.lock().unwrap();
                    for frame in data.chunks_mut(channels) {
                        let s = (q.pop_front().unwrap_or(0.0).clamp(-1.0, 1.0) * 32767.0) + 32768.0;
                        let sample = s.clamp(0.0, 65535.0) as u16;
                        for ch in frame {
                            *ch = sample;
                        }
                    }
                },
                err_cb,
                None,
            ),
            other => return Err(format!("unsupported output format {other:?}")),
        }
        .map_err(|e| format!("output stream build: {e}"))?;

        stream.play().map_err(|e| format!("output stream play: {e}"))?;
        Ok(Self { buffer, _stream: stream, device_rate })
    }

    /// Enqueues raw little-endian PCM16 @ 24 kHz mono samples, resampling linearly to device rate.
    pub fn push_pcm16_24k(&self, bytes: &[u8]) {
        if bytes.len() < 2 {
            return;
        }
        let samples_24k: Vec<f32> = bytes
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
            .collect();
        let mut q = self.buffer.lock().unwrap();
        if self.device_rate == LIVE_OUT_RATE || samples_24k.is_empty() {
            q.extend(samples_24k);
            return;
        }
        let ratio = LIVE_OUT_RATE as f64 / self.device_rate as f64;
        let out_len = ((samples_24k.len() as f64) / ratio).round() as usize;
        for i in 0..out_len {
            let pos = i as f64 * ratio;
            let idx = (pos.floor() as usize).min(samples_24k.len() - 1);
            let next = (idx + 1).min(samples_24k.len() - 1);
            let frac = (pos - idx as f64) as f32;
            let v = samples_24k[idx] * (1.0 - frac) + samples_24k[next] * frac;
            q.push_back(v);
        }
    }

    /// Clears queued audio immediately on user barge-in.
    pub fn clear(&self) {
        self.buffer.lock().unwrap().clear();
    }

    pub fn is_playing(&self) -> bool {
        !self.buffer.lock().unwrap().is_empty()
    }
}

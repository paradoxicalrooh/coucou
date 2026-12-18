// Audio spectrum visualizer over WASAPI loopback (via `cpal` + pure-Rust FFT).
//
// Runs ONLY while `set_music_visualizer_active(true)` is active (Music card/pill
// visible & playing with `spectrum` or `string` artwork style). Zero CPU when idle.

use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};

use crate::speech::audio;

const FFT_SIZE: usize = 512;
const BANDS: usize = 20;

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Pure radix-2 Cooley-Tukey FFT on `FFT_SIZE` real samples -> `BANDS` normalized magnitudes.
pub fn compute_bands(samples: &[f32]) -> Vec<f32> {
    let mut re = [0.0f32; FFT_SIZE];
    let mut im = [0.0f32; FFT_SIZE];
    let n = samples.len().min(FFT_SIZE);
    for i in 0..n {
        // Hann window reduces spectral leakage.
        let w = 0.5 * (1.0 - (2.0 * PI * i as f32 / (FFT_SIZE - 1) as f32).cos());
        re[i] = samples[i] * w;
    }

    // Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..FFT_SIZE {
        let mut bit = FFT_SIZE >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
        }
    }

    // Butterfly stages.
    let mut len = 2usize;
    while len <= FFT_SIZE {
        let half = len / 2;
        let angle = -2.0 * PI / len as f32;
        let wlen_re = angle.cos();
        let wlen_im = angle.sin();
        for start in (0..FFT_SIZE).step_by(len) {
            let mut w_re = 1.0f32;
            let mut w_im = 0.0f32;
            for k in 0..half {
                let u_re = re[start + k];
                let u_im = im[start + k];
                let v_re = re[start + k + half] * w_re - im[start + k + half] * w_im;
                let v_im = re[start + k + half] * w_im + im[start + k + half] * w_re;
                re[start + k] = u_re + v_re;
                im[start + k] = u_im + v_im;
                re[start + k + half] = u_re - v_re;
                im[start + k + half] = u_im - v_im;
                let next_re = w_re * wlen_re - w_im * wlen_im;
                w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_re;
            }
        }
        len <<= 1;
    }

    // Group FFT bins (1..FFT_SIZE/2) into BANDS log-spaced buckets.
    let half_bins = FFT_SIZE / 2;
    let mut out = Vec::with_capacity(BANDS);
    for b in 0..BANDS {
        let lo = ((1.0f32).ln() + (b as f32 / BANDS as f32) * ((half_bins as f32).ln())).exp().floor() as usize;
        let hi = (((1.0f32).ln() + ((b + 1) as f32 / BANDS as f32) * ((half_bins as f32).ln())).exp().ceil() as usize)
            .max(lo + 1)
            .min(half_bins);
        let mut sum = 0.0f32;
        for bin in lo..hi {
            sum += (re[bin] * re[bin] + im[bin] * im[bin]).sqrt();
        }
        let avg = sum / ((hi - lo) as f32 * (FFT_SIZE as f32 * 0.25));
        out.push((avg * 3.5).clamp(0.0, 1.0));
    }
    out
}

#[tauri::command]
pub fn set_music_visualizer_active(app: AppHandle, active: bool) {
    let was = ACTIVE.swap(active, Ordering::AcqRel);
    if active && !was {
        std::thread::Builder::new()
            .name("coucou-music-viz".into())
            .spawn(move || run_loop(app))
            .ok();
    }
}

fn run_loop(app: AppHandle) {
    let (tx, rx) = mpsc::sync_channel::<Vec<f32>>(4);
    let capture = audio::Capture::start(audio::Source::System, move |samples| {
        let _ = tx.try_send(samples.to_vec());
    });
    let Ok(_guard) = capture else {
        ACTIVE.store(false, Ordering::Release);
        return;
    };

    let mut ring = Vec::with_capacity(FFT_SIZE * 2);
    let mut last_emit = Instant::now();
    let frame = Duration::from_millis(33); // ~30 fps

    while ACTIVE.load(Ordering::Acquire) {
        match rx.recv_timeout(Duration::from_millis(80)) {
            Ok(chunk) => {
                ring.extend_from_slice(&chunk);
                if ring.len() > FFT_SIZE {
                    let drop_n = ring.len() - FFT_SIZE;
                    ring.drain(..drop_n);
                }
                if ring.len() == FFT_SIZE && last_emit.elapsed() >= frame {
                    last_emit = Instant::now();
                    let bands = compute_bands(&ring);
                    let _ = app.emit_to(crate::island::WINDOW_LABEL, "music-bands", bands);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_input_gives_zero_bands_and_tone_peaks() {
        let silence = vec![0.0f32; FFT_SIZE];
        let bands = compute_bands(&silence);
        assert_eq!(bands.len(), BANDS);
        assert!(bands.iter().all(|&b| b == 0.0));

        // 1 kHz sine at 16 kHz sample rate -> bin 32.
        let tone: Vec<f32> = (0..FFT_SIZE)
            .map(|i| (2.0 * PI * 1000.0 * i as f32 / 16_000.0).sin() * 0.8)
            .collect();
        let tone_bands = compute_bands(&tone);
        assert!(tone_bands.iter().any(|&b| b > 0.2));
    }
}

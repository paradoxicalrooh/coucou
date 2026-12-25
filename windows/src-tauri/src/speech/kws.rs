//! Lightweight offline streaming Keyword Spotter (KWS) powered by the
//! `sherpa-onnx` 1.13.8 crate already statically linked in Coucou.
//!
//! Uses the official pinned Apache-2.0 GigaSpeech 3.3M int8 Zipformer model:
//! - ~17.6 MB one-time download (~6.0 MB on disk after removing archive)
//! - ~25 MB RAM, < 1% CPU, 0 cross-script Whisper hallucinations
//! - Open vocabulary: compiles any custom wake phrase via `tokens.txt` BPE pieces

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use sherpa_onnx::{
    KeywordSpotter, KeywordSpotterConfig, OnlineModelConfig, OnlineStream,
    OnlineTransducerModelConfig,
};

use super::SAMPLE_RATE;

pub const KWS_DIR_NAME: &str = "kws-zipformer-gigaspeech-3.3m";
const ARCHIVE_FOLDER: &str = "sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01";
const ARCHIVE_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/kws-models/sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01.tar.bz2";
pub const ARCHIVE_SIZE: u64 = 17_626_723;
const ARCHIVE_SHA256: &str = "f170013b4716e41b62b9bfd809687c207cef798ef9bc6534d524e17af9b6561a";

const ENCODER_FILE: &str = "encoder-epoch-12-avg-2-chunk-16-left-64.int8.onnx";
const DECODER_FILE: &str = "decoder-epoch-12-avg-2-chunk-16-left-64.onnx";
const JOINER_FILE: &str = "joiner-epoch-12-avg-2-chunk-16-left-64.int8.onnx";
const TOKENS_FILE: &str = "tokens.txt";

// Pinned byte sizes from the standard (non-mobile) archive — avoids sherpa-onnx #4443
// where the `-mobile` encoder crashes at `/downsample/Reshape_1` on CPU.
// Also automatically invalidates any previously downloaded `-mobile` encoder (4,000,908 B).
const REQUIRED_FILES: &[(&str, u64)] = &[
    (ENCODER_FILE, 4_807_159),
    (DECODER_FILE, 1_063_189),
    (JOINER_FILE, 163_380),
    (TOKENS_FILE, 5_006),
];

pub fn model_dir() -> PathBuf {
    super::models_dir().join(KWS_DIR_NAME)
}

pub fn is_present() -> bool {
    let dir = model_dir();
    REQUIRED_FILES.iter().all(|(name, size)| {
        std::fs::metadata(dir.join(name))
            .map(|m| m.len() == *size)
            .unwrap_or(false)
    })
}

pub fn remove_model() {
    let _ = std::fs::remove_dir_all(model_dir());
}

/// Downloads, SHA-256 checks, and extracts only the 4 int8 runtime files (~5.2 MB).
pub async fn download_model(mut on_progress: impl FnMut(f64)) -> Result<(), String> {
    let dir = model_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let part = dir.join(".kws.tar.bz2.part");

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .user_agent(concat!("Coucou/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;

    let mut resp = client
        .get(ARCHIVE_URL)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("KWS model download — HTTP {}", resp.status().as_u16()));
    }

    let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut got: u64 = 0;
    let mut last_emit = Instant::now();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        out.write_all(&chunk).map_err(|e| e.to_string())?;
        hash.update(&chunk);
        got += chunk.len() as u64;
        if got > ARCHIVE_SIZE {
            break;
        }
        if last_emit.elapsed() > Duration::from_millis(200) {
            last_emit = Instant::now();
            on_progress((got as f64 / ARCHIVE_SIZE as f64).min(0.95));
        }
    }
    out.flush().map_err(|e| e.to_string())?;
    drop(out);

    let hex: String = hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if got != ARCHIVE_SIZE || hex != ARCHIVE_SHA256 {
        let _ = std::fs::remove_file(&part);
        return Err("KWS archive checksum or size mismatch.".into());
    }

    let mut cmd = std::process::Command::new("tar");
    cmd.args([
        "-xjf",
        &part.to_string_lossy(),
        "-C",
        &dir.to_string_lossy(),
        "--strip-components=1",
        &format!("{ARCHIVE_FOLDER}/{ENCODER_FILE}"),
        &format!("{ARCHIVE_FOLDER}/{DECODER_FILE}"),
        &format!("{ARCHIVE_FOLDER}/{JOINER_FILE}"),
        &format!("{ARCHIVE_FOLDER}/{TOKENS_FILE}"),
    ]);
    let status = crate::platform::no_console(&mut cmd)
        .status()
        .map_err(|e| format!("tar extraction failed: {e}"))?;
    let _ = std::fs::remove_file(&part);
    if !status.success() {
        return Err(format!("tar exited with status {status}"));
    }
    if !is_present() {
        return Err("KWS extracted files are incomplete.".into());
    }
    on_progress(1.0);
    Ok(())
}

/// Reads the SentencePiece BPE token strings and their merge-order IDs from `tokens.txt`.
pub fn load_vocab(tokens_path: &std::path::Path) -> Result<HashMap<String, u32>, String> {
    let raw = std::fs::read_to_string(tokens_path).map_err(|e| e.to_string())?;
    let mut map = HashMap::new();
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(tok), Some(id_s)) = (parts.next(), parts.next()) {
            if !tok.is_empty() && !tok.starts_with('<') {
                if let Ok(id) = id_s.parse::<u32>() {
                    map.insert(tok.to_string(), id);
                }
            }
        }
    }
    Ok(map)
}

/// Optimal minimum-token-count SentencePiece DP encoding (breaking ties by lower token ID,
/// which tracks BPE merge frequency in `tokens.txt` — e.g. `▁ L IGHT` instead of `▁LI G H T`).
fn encode_word(word: &str, vocab: &HashMap<String, u32>) -> Option<Vec<String>> {
    let upper = word.trim().to_ascii_uppercase();
    if upper.is_empty() || !upper.is_ascii() {
        return None;
    }
    let full = format!("\u{2581}{upper}");
    let chars: Vec<char> = full.chars().collect();
    let n = chars.len();
    // dp[i] = best (token_count, sum_token_id, next_index, token_string) for suffix chars[i..].
    let mut dp: Vec<Option<(usize, u64, usize, String)>> = vec![None; n + 1];
    dp[n] = Some((0, 0, n, String::new()));
    for i in (0..n).rev() {
        let max_end = (i + 16).min(n);
        let mut best: Option<(usize, u64, usize, String)> = None;
        for j in (i + 1..=max_end).rev() {
            let cand: String = chars[i..j].iter().collect();
            if let (Some(&id), Some((tail_len, tail_cost, _, _))) = (vocab.get(&cand), &dp[j]) {
                let score = (tail_len + 1, tail_cost + u64::from(id));
                if best
                    .as_ref()
                    .is_none_or(|(bl, bc, _, _)| score < (*bl, *bc))
                {
                    best = Some((score.0, score.1, j, cand));
                }
            }
        }
        dp[i] = best;
    }
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < n {
        let (_, _, next_i, tok) = dp[i].clone()?;
        out.push(tok);
        i = next_i;
    }
    (!out.is_empty()).then_some(out)
}

/// Tokenizes a Latin wake phrase into space-separated `tokens.txt` pieces.
pub fn tokenize_phrase(phrase: &str, vocab: &HashMap<String, u32>) -> Option<String> {
    let mut pieces = Vec::new();
    for word in phrase.split(|c: char| !c.is_ascii_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        pieces.extend(encode_word(word, vocab)?);
    }
    (!pieces.is_empty()).then(|| pieces.join(" "))
}

/// Builds a `sherpa-onnx` `keywords_buf` string for the user's custom wake phrase,
/// adding up to 3 common accent substitutions (e.g. `V→B`, `E→A`) if valid in `vocab`.
pub fn build_keywords_buf(phrase: &str, vocab: &HashMap<String, u32>, threshold: f32) -> Result<String, String> {
    // sherpa-onnx parses keyword lines by whitespace; spaces inside `@label` are treated
    // as extra token IDs and abort `InitKeywords`. Replace whitespace with `_`.
    let label = phrase
        .trim()
        .replace(['@', ':', '#', '\n', '\r'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("_");
    let label = if label.is_empty() { "Wake".to_string() } else { label };
    let boost = 1.5f32;
    let thr = threshold.clamp(0.10, 0.60);

    let mut variants = vec![phrase.trim().to_string()];
    let upper = phrase.trim().to_ascii_uppercase();
    if upper.contains('V') {
        variants.push(upper.replace('V', "B"));
    }
    if upper.contains("ER") {
        variants.push(upper.replace("ER", "AR"));
    }
    if upper.contains("ER") && upper.contains('V') {
        variants.push(upper.replace("ER", "AR").replace('V', "B"));
    }
    variants.dedup();

    let mut lines = Vec::new();
    let mut seen_toks = HashSet::new();
    for v in variants.into_iter().take(4) {
        if let Some(toks) = tokenize_phrase(&v, vocab) {
            if seen_toks.insert(toks.clone()) {
                lines.push(format!("{toks} :{boost:.2} #{thr:.2} @{label}"));
            }
        }
    }
    if lines.is_empty() {
        return Err(format!(
            "Could not encode wake phrase \"{phrase}\" with the English KWS vocabulary."
        ));
    }
    Ok(lines.join("\n"))
}

pub struct Spotter {
    kws: KeywordSpotter,
    stream: OnlineStream,
}

impl Spotter {
    pub fn create(phrase: &str, sensitivity: f32) -> Result<Self, String> {
        if !is_present() {
            return Err("KWS wake model is not downloaded yet.".into());
        }
        Self::create_from_dir(&model_dir(), phrase, sensitivity)
    }

    pub fn create_from_dir(dir: &std::path::Path, phrase: &str, sensitivity: f32) -> Result<Self, String> {
        let tokens_path = dir.join(TOKENS_FILE);
        let vocab = load_vocab(&tokens_path)?;
        // Higher UI sensitivity (0.1..=1.0) maps to a slightly lower KWS trigger threshold (0.40..=0.18).
        let threshold = (0.42 - sensitivity.clamp(0.1, 1.0) * 0.24).clamp(0.18, 0.40);
        let keywords_buf = build_keywords_buf(phrase, &vocab, threshold)?;

        let config = KeywordSpotterConfig {
            model_config: OnlineModelConfig {
                transducer: OnlineTransducerModelConfig {
                    encoder: Some(dir.join(ENCODER_FILE).to_string_lossy().to_string()),
                    decoder: Some(dir.join(DECODER_FILE).to_string_lossy().to_string()),
                    joiner: Some(dir.join(JOINER_FILE).to_string_lossy().to_string()),
                },
                tokens: Some(tokens_path.to_string_lossy().to_string()),
                num_threads: 1,
                provider: Some("cpu".into()),
                debug: false,
                ..Default::default()
            },
            max_active_paths: 4,
            num_trailing_blanks: 1,
            keywords_score: 1.5,
            keywords_threshold: threshold,
            keywords_file: None,
            keywords_buf: Some(keywords_buf.clone()),
            ..Default::default()
        };

        let kws = KeywordSpotter::create(&config)
            .ok_or_else(|| "Failed to initialize sherpa-onnx KeywordSpotter.".to_string())?;
        let stream = kws.create_stream();
        crate::log::line(format!(
            "voice kws: ready (phrase=« {phrase} », thr={threshold:.2}, lines={})",
            keywords_buf.lines().count()
        ));
        Ok(Self {
            kws,
            stream,
        })
    }

    /// Feeds 16 kHz mono samples into the streaming spotter; returns matched keyword label if triggered.
    pub fn feed(&mut self, samples_16k: &[f32]) -> Option<String> {
        self.stream.accept_waveform(SAMPLE_RATE as i32, samples_16k);
        while self.kws.is_ready(&self.stream) {
            self.kws.decode(&self.stream);
            if let Some(res) = self.kws.get_result(&self.stream) {
                let kw = res.keyword.trim();
                if !kw.is_empty() {
                    self.kws.reset(&self.stream);
                    return Some(kw.to_string());
                }
            }
        }
        None
    }

    pub fn reset(&mut self) {
        self.kws.reset(&self.stream);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_vocab() -> HashMap<String, u32> {
        [
            ("\u{2581}", 20),
            ("\u{2581}MIN", 360),
            ("ER", 38),
            ("AR", 45),
            ("V", 97),
            ("B", 34),
            ("A", 25),
            ("\u{2581}HE", 200),
            ("Y", 50),
            ("\u{2581}GO", 150),
            ("O", 26),
            ("G", 40),
            ("LE", 80),
            ("\u{2581}LI", 172),
            ("L", 41),
            ("H", 42),
            ("T", 27),
            ("IGHT", 166),
            ("\u{2581}UP", 141),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
    }

    #[test]
    fn encodes_minerva_and_accent_variants_for_kws() {
        let vocab = sample_vocab();
        assert_eq!(tokenize_phrase("Minerva", &vocab).as_deref(), Some("\u{2581}MIN ER V A"));
        assert_eq!(tokenize_phrase("light up", &vocab).as_deref(), Some("\u{2581} L IGHT \u{2581}UP"));
        let buf = build_keywords_buf("Minerva", &vocab, 0.25).unwrap();
        assert!(buf.contains("\u{2581}MIN ER V A"), "{buf}");
        assert!(buf.contains("\u{2581}MIN ER B A"), "{buf}");
        assert!(buf.contains("\u{2581}MIN AR B A"), "{buf}");
        assert!(buf.contains("@Minerva"), "{buf}");
        let hey = build_keywords_buf("Hey Google", &vocab, 0.25).unwrap();
        assert!(hey.contains("@Hey_Google"), "{hey}");
        assert!(!hey.contains("@Hey Google"), "{hey}");
        assert!(tokenize_phrase("मिनर्वा", &vocab).is_none());
    }

    #[test]
    #[ignore]
    fn verifies_standard_kws_real_inference() {
        let dir = PathBuf::from(std::env::var("TEMP").unwrap())
            .join("kws-std-check")
            .join(ARCHIVE_FOLDER);
        let mut sp = Spotter::create_from_dir(&dir, "Minerva", 0.7).expect("Spotter::create_from_dir");
        // Test 20 ms chunks (matching WASAPI/Capture), 1 s silence, and 1 s tone.
        let zero_chunk = vec![0.0f32; 320];
        for _ in 0..75 {
            assert!(sp.feed(&zero_chunk).is_none());
        }
        let tone: Vec<f32> = (0..16_000).map(|i| ((i as f32) * 0.1).sin() * 0.1).collect();
        let _ = sp.feed(&tone);
        sp.reset();
        // Verify real speech audio keyword spotting using test_wavs/0.wav ("LIGHT UP").
        let wav = sherpa_onnx::Wave::read(dir.join("test_wavs").join("0.wav").to_string_lossy().as_ref())
            .expect("read test_wavs/0.wav");
        let mut sp_lu = Spotter::create_from_dir(&dir, "light up", 0.7).expect("Spotter light up");
        let mut hit = None;
        let tail = vec![0.0f32; 8_000];
        for chunk in wav.samples().chunks(320).chain(tail.chunks(320)) {
            if let Some(kw) = sp_lu.feed(chunk) {
                hit = Some(kw);
                break;
            }
        }
        eprintln!("test_wavs/0.wav hit={hit:?}");
        assert!(hit.is_some(), "expected KWS to detect 'light up' in test_wavs/0.wav");
    }
}

// « OK Coucou »: hearing the wake phrase in what Parakeet wrote, and telling
// speech from silence on the microphone. Nothing here touches the OS.

/// Lower case, accents gone, everything but letters and digits a space.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        let base = match c {
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ÿ' | 'ý' => 'y',
            'ñ' => 'n',
            c if c.is_alphanumeric() => c,
            // Preserve Devanagari matras, virama, anusvara, nukta, etc. (combining marks).
            c if ('\u{0900}'..='\u{097F}').contains(&c) && !matches!(c, '।' | '॥') => c,
            _ => ' ',
        };
        out.push(base);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How Parakeet may write "OK".
fn is_ok(word: &str) -> bool {
    matches!(word, "ok" | "okay" | "oke" | "okey" | "hey")
}

/// How Parakeet may write "coucou", in one word. Said with a Brazilian
/// Portuguese accent it comes out as "cocku" (#813), with a Spanish accent as
/// "coco" (the Mac's spotter takes "coco" too); the others are the close spellings
/// of those accents. Not "cool": "okay, cool" is too common to wake on, nor
/// "gogo": "okay, go go" is something people say.
fn is_coucou(word: &str) -> bool {
    matches!(
        word,
        "coucou"
            | "coucous"
            | "cuckoo"
            | "cucu"
            | "kuku"
            | "koukou"
            | "cookoo"
            | "coocoo"
            | "cocou"
            | "kukuu"
            | "couscous"
            | "cocku"
            | "cocu"
            | "cuco"
            | "cuku"
            | "coku"
            | "kuko"
            | "coco"
    )
}

/// …or in two.
fn is_coucou_pair(a: &str, b: &str) -> bool {
    matches!(
        (a, b),
        ("cou", "cou") | ("coo", "coo") | ("ku", "ku") | ("cu", "cu") | ("koo", "koo") | ("cuck", "oo") | ("co", "co")
    )
}

/// When `text` holds the wake phrase, what was said after it (maybe nothing).
/// The words keep their case and punctuation, as Parakeet wrote them.
pub fn after_wake(text: &str) -> Option<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let norm: Vec<String> = words.iter().map(|w| normalize(w)).collect();
    // "o.k." and "o k" become two tokens: glue them.
    let mut i = 0;
    while i < norm.len() {
        let mut ok_end = None;
        if is_ok(&norm[i]) {
            ok_end = Some(i + 1);
        } else if norm[i] == "o k" || (norm[i] == "o" && norm.get(i + 1).map(String::as_str) == Some("k")) {
            ok_end = Some(if norm[i] == "o" { i + 2 } else { i + 1 });
        }
        if let Some(j) = ok_end {
            // A word made of two ("ok coucou" written as one token is rare but happens).
            if let Some(w) = norm.get(j) {
                let parts: Vec<&str> = w.split(' ').collect();
                if parts.len() == 1 && is_coucou(parts[0]) {
                    return Some(words[j + 1..].join(" ").trim_start_matches([',', '.', '!', ' ']).trim().to_string());
                }
                if let Some(next) = norm.get(j + 1) {
                    if is_coucou_pair(w, next) {
                        return Some(words[j + 2..].join(" ").trim_start_matches([',', '.', '!', ' ']).trim().to_string());
                    }
                }
            }
        }
        // "okcoucou" in one piece.
        if let Some(rest) = norm[i].strip_prefix("okay").or_else(|| norm[i].strip_prefix("ok")) {
            if is_coucou(rest.trim()) {
                return Some(words[i + 1..].join(" ").trim().to_string());
            }
        }
        i += 1;
    }
    None
}

fn edit_distance_at_most_one(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let ab: Vec<char> = a.chars().collect();
    let bb: Vec<char> = b.chars().collect();
    let la = ab.len();
    let lb = bb.len();
    if la.abs_diff(lb) > 1 {
        return false;
    }
    let mut i = 0;
    let mut j = 0;
    let mut diffs = 0;
    while i < la && j < lb {
        if ab[i] == bb[j] {
            i += 1;
            j += 1;
        } else {
            diffs += 1;
            if diffs > 1 {
                return false;
            }
            if la > lb {
                i += 1;
            } else if lb > la {
                j += 1;
            } else {
                i += 1;
                j += 1;
            }
        }
    }
    if i < la || j < lb {
        diffs += 1;
    }
    diffs <= 1
}

/// True when `phrase` contains at least one alphabetic character and all
/// alphabetic characters are ASCII Latin (used to lock wake-mode Whisper to English).
pub fn is_latin_phrase(phrase: &str) -> bool {
    let mut has_alpha = false;
    for c in phrase.chars() {
        if c.is_alphabetic() {
            if !c.is_ascii_alphabetic() {
                return false;
            }
            has_alpha = true;
        }
    }
    has_alpha
}

/// Generic phonetic folding for Latin wake words (stopgap for ASR accent drift):
/// folds `v`/`w` -> `b`, `e` -> `a`, and collapses consecutive repeated characters.
/// Non-ASCII words (e.g. Devanagari) are returned unchanged.
pub fn phonetic_fold(word: &str) -> String {
    if !word.is_ascii() {
        return word.to_string();
    }
    let mut out = String::with_capacity(word.len());
    let mut prev: Option<char> = None;
    for c in word.chars() {
        let mapped = match c {
            'v' | 'w' => 'b',
            'e' => 'a',
            other => other,
        };
        if prev != Some(mapped) {
            out.push(mapped);
            prev = Some(mapped);
        }
    }
    out
}

fn matches_wake_word(heard: &str, target: &str) -> bool {
    if heard == target {
        return true;
    }
    if target == "minerva" && matches!(heard, "मिनर्वा" | "मनर्वा" | "मिनरवा" | "minerwa" | "menerva" | "manerva") {
        return true;
    }
    if target == "jiwa" && matches!(heard, "जीवा" | "जिवा" | "jeeva" | "jiva") {
        return true;
    }
    if target.chars().count() >= 5 && edit_distance_at_most_one(heard, target) {
        return true;
    }
    if target.is_ascii() && heard.is_ascii() {
        let pt = phonetic_fold(target);
        if pt.chars().count() >= 5 && phonetic_fold(heard) == pt {
            return true;
        }
    }
    false
}

/// Custom wake phrase detector: delegates to `after_wake` for the built-in
/// « OK Coucou » variants, and matches contiguous normalized word sequences
/// for user-defined wake phrases like "Minerva" or "Hey Mochi".
pub fn after_wake_phrase(text: &str, phrase: &str) -> Option<String> {
    let norm_phrase = normalize(phrase);
    if norm_phrase.is_empty() || norm_phrase == "ok coucou" || norm_phrase == "okay coucou" {
        return after_wake(text);
    }
    let target: Vec<&str> = norm_phrase.split_whitespace().collect();
    if target.is_empty() {
        return after_wake(text);
    }
    let norm_joined = normalize(text);
    let norm_words: Vec<&str> = norm_joined.split_whitespace().collect();
    if norm_words.len() < target.len() {
        return None;
    }
    for i in 0..=(norm_words.len() - target.len()) {
        let matched = if target.len() == 1 {
            matches_wake_word(norm_words[i], target[0])
        } else {
            norm_words[i..i + target.len()] == target[..]
        };
        if matched {
            // Reconstruct the trailing words from the original text by skipping
            // `i + target.len()` normalized tokens, advancing strictly forward
            // so duplicate words earlier in the sentence never jump backwards.
            let mut skipped = 0usize;
            let mut byte_idx = text.len();
            let base = text.as_ptr() as usize;
            for part in text.split_whitespace() {
                let part_start = (part.as_ptr() as usize).saturating_sub(base);
                let count = normalize(part).split_whitespace().count();
                if skipped + count > i + target.len() {
                    byte_idx = part_start.min(text.len());
                    break;
                }
                skipped += count;
                if skipped == i + target.len() {
                    byte_idx = (part_start + part.len()).min(text.len());
                    break;
                }
            }
            let rest = text[byte_idx..]
                .trim_start_matches([',', '.', '!', ':', ';', '-', ' '])
                .trim()
                .to_string();
            return Some(rest);
        }
    }
    None
}

/// Speech or silence, 30 ms at a time, against a noise floor that follows the
/// room. A stretch of speech is handed out once followed by `hangover` frames
/// of silence, or when it gets too long.
pub struct Vad {
    floor: f32,
    in_speech: bool,
    speech_frames: usize,
    silent_frames: usize,
    frame: Vec<f32>,
    /// The current stretch, with a little audio from before it began.
    current: Vec<f32>,
    preroll: std::collections::VecDeque<f32>,
    /// Silence that ends a stretch, in frames.
    pub hangover: usize,
    /// Detection sensitivity (0.1..=1.0, default 0.5).
    pub sensitivity: f32,
}

pub const FRAME: usize = 480; // 30 ms at 16 kHz
const PREROLL: usize = 16_000 * 3 / 10;
const MAX_SEGMENT: usize = 16_000 * 12;

impl Default for Vad {
    fn default() -> Self {
        Self {
            floor: 0.004,
            in_speech: false,
            speech_frames: 0,
            silent_frames: 0,
            frame: Vec::with_capacity(FRAME),
            current: Vec::new(),
            preroll: std::collections::VecDeque::with_capacity(PREROLL),
            hangover: 15,
            sensitivity: 0.7,
        }
    }
}

impl Vad {
    #[cfg(test)]
    pub fn in_speech(&self) -> bool {
        self.in_speech
    }

    /// Feeds 16 kHz samples; the stretches of speech that ended.
    pub fn feed(&mut self, samples: &[f32]) -> Vec<Vec<f32>> {
        let sens = self.sensitivity.clamp(0.1, 1.0);
        let mult = (2.6 - (sens - 0.5) * 1.6).max(1.3);
        let min_rms = (0.006 - (sens - 0.5) * 0.007).max(0.002);
        let mut done = Vec::new();
        for &s in samples {
            self.frame.push(s);
            if self.frame.len() < FRAME {
                continue;
            }
            let rms = (self.frame.iter().map(|x| x * x).sum::<f32>() / FRAME as f32).sqrt();
            let speech = rms > (self.floor * mult).max(min_rms);
            if !speech && !self.in_speech {
                self.floor = self.floor * 0.97 + rms * 0.03;
            }
            if self.in_speech {
                self.current.extend_from_slice(&self.frame);
                if speech {
                    self.silent_frames = 0;
                } else {
                    self.silent_frames += 1;
                }
                if self.silent_frames >= self.hangover || self.current.len() >= MAX_SEGMENT {
                    done.push(std::mem::take(&mut self.current));
                    self.in_speech = false;
                    self.speech_frames = 0;
                    self.silent_frames = 0;
                }
            } else if speech {
                self.speech_frames += 1;
                if self.speech_frames >= 2 {
                    self.in_speech = true;
                    self.current = self.preroll.drain(..).collect();
                    self.current.extend_from_slice(&self.frame);
                }
            } else {
                self.speech_frames = 0;
            }
            if !self.in_speech {
                for &x in &self.frame {
                    if self.preroll.len() == PREROLL {
                        self.preroll.pop_front();
                    }
                    self.preroll.push_back(x);
                }
            }
            self.frame.clear();
        }
        done
    }

    /// Forgets what is being heard (Coucou speaks, or dictation starts).
    pub fn reset(&mut self) {
        self.in_speech = false;
        self.speech_frames = 0;
        self.silent_frames = 0;
        self.current.clear();
        self.preroll.clear();
        self.frame.clear();
    }
}

/// "hi-IN" for Hindi (Devanagari), "fr-FR" for French, else None (system language).
pub fn speech_lang(text: &str) -> Option<&'static str> {
    if text.chars().any(|c| ('\u{0900}'..='\u{097F}').contains(&c)) {
        return Some("hi-IN");
    }
    let n = normalize(text);
    let words: Vec<&str> = n.split(' ').collect();
    let french = ["le", "la", "les", "est", "tu", "vous", "je", "un", "une", "des", "pour", "pas", "c", "et", "sur", "avec", "ton", "ta"];
    let count = words.iter().filter(|w| french.contains(w)).count();
    (count * 6 >= words.len().max(1) && count >= 1).then_some("fr-FR")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wake_phrase_however_parakeet_writes_it() {
        assert_eq!(after_wake("OK Coucou, play some music.").as_deref(), Some("play some music."));
        assert_eq!(after_wake("Okay, coucou! Quelle heure est-il ?").as_deref(), Some("Quelle heure est-il ?"));
        assert_eq!(after_wake("O.K. Cuckoo what's the weather").as_deref(), Some("what's the weather"));
        assert_eq!(after_wake("ok cou cou ajoute Stripe").as_deref(), Some("ajoute Stripe"));
        assert_eq!(after_wake("OK Coucou.").as_deref(), Some(""));
        assert_eq!(after_wake("Hey coucou, ça va ?").as_deref(), Some("ça va ?"));
        // A Brazilian speaker's « OK Coucou », as Parakeet wrote it (#813).
        assert_eq!(after_wake("Okay, cocku.").as_deref(), Some(""));
        assert_eq!(after_wake("Ok, cocku, que horas são?").as_deref(), Some("que horas são?"));
        assert_eq!(after_wake("Okay, cuco.").as_deref(), Some(""));
        // "cool" stays out: it is what people say, not the wake phrase.
        assert_eq!(after_wake("Okay, cool."), None);
        assert_eq!(after_wake("Okay, cool cool."), None);
        // A Spanish speaker's « OK Coucou », as Parakeet wrote it.
        assert_eq!(after_wake("Okay, coco.").as_deref(), Some(""));
        assert_eq!(after_wake("Okay, Co Co, ¿qué hora es?").as_deref(), Some("¿qué hora es?"));
        // "go go" stays out, and another assistant's wake phrase never wakes Coucou.
        assert_eq!(after_wake("Okay, go go."), None);
        assert_eq!(after_wake("Okay, Google."), None);
        assert_eq!(after_wake("on a dit coucou à Paul"), None);
        assert_eq!(after_wake("ok let's go"), None);
        assert_eq!(normalize("Ça VA, Élodie ?"), "ca va elodie");
    }

    #[test]
    fn speech_is_cut_after_a_pause() {
        let mut vad = Vad::default();
        let silence = vec![0.0f32; 16_000];
        let tone: Vec<f32> = (0..16_000).map(|i| (i as f32 * 0.1).sin() * 0.3).collect();
        assert!(vad.feed(&silence).is_empty());
        assert!(vad.feed(&tone).is_empty());
        assert!(vad.in_speech());
        let out = vad.feed(&silence);
        assert_eq!(out.len(), 1);
        // The tone, a pre-roll before it and the hangover after it.
        assert!(out[0].len() > 16_000 && out[0].len() <= 16_000 + 25 * FRAME + PREROLL + 2 * FRAME);
        assert!(!vad.in_speech());
    }

    #[test]
    fn french_answers_are_spoken_in_french() {
        assert_eq!(speech_lang("C'est fait, j'ai ajouté Stripe pour toi."), Some("fr-FR"));
        assert_eq!(speech_lang("Done, Stripe is in the island."), None);
    }

    #[test]
    fn hindi_answers_are_spoken_in_hindi() {
        assert_eq!(speech_lang("नमस्ते, मैं आपकी कैसे मदद कर सकती हूँ?"), Some("hi-IN"));
    }

    #[test]
    fn custom_wake_phrase_matches_normalized_words() {
        assert_eq!(
            after_wake_phrase("Hey Mochi, check my unread emails", "Hey Mochi").as_deref(),
            Some("check my unread emails")
        );
        assert_eq!(after_wake_phrase("Hey Mochi!", "Hey Mochi").as_deref(), Some(""));
        assert_eq!(after_wake_phrase("Hello Mochi", "Hey Mochi"), None);
    }

    #[test]
    fn minerva_wake_phrase_matches_with_minor_asr_variants() {
        assert_eq!(
            after_wake_phrase("Minerva, what time is it?", "Minerva").as_deref(),
            Some("what time is it?")
        );
        assert_eq!(
            after_wake_phrase("Hey Minerva open settings", "Minerva").as_deref(),
            Some("open settings")
        );
        assert_eq!(
            after_wake_phrase("Menerva check my mail", "Minerva").as_deref(),
            Some("check my mail")
        );
        assert_eq!(
            after_wake_phrase("मिनर्वा chrome kholo", "Minerva").as_deref(),
            Some("chrome kholo")
        );
        assert_eq!(after_wake_phrase("Minerva!", "Minerva").as_deref(), Some(""));
    }

    #[test]
    fn custom_wake_phrase_does_not_jump_backwards_on_duplicate_words() {
        assert_eq!(
            after_wake_phrase("open the door, JARVIS open settings", "JARVIS").as_deref(),
            Some("open settings")
        );
        assert_eq!(
            after_wake_phrase("foo bar hey-mochi baz foo", "hey mochi").as_deref(),
            Some("baz foo")
        );
        assert_eq!(
            after_wake_phrase("hi hi, JARVIS, hi-there!", "JARVIS").as_deref(),
            Some("hi-there!")
        );
    }

    #[test]
    fn phonetic_folding_matches_minerva_variants_and_rejects_ordinary_phrases() {
        assert!(is_latin_phrase("Minerva"));
        assert!(is_latin_phrase("Hey Mochi"));
        assert!(!is_latin_phrase("मिनर्वा"));
        assert!(!is_latin_phrase("   "));

        assert_eq!(phonetic_fold("minerva"), "minarba");
        assert_eq!(phonetic_fold("minarba"), "minarba");
        assert_eq!(phonetic_fold("minaarba"), "minarba");
        assert_eq!(phonetic_fold("minerba"), "minarba");

        // Variants seen in real coucou.log must wake Minerva:
        assert_eq!(after_wake_phrase("Minarba, open Chrome", "Minerva").as_deref(), Some("open Chrome"));
        assert_eq!(after_wake_phrase("Minaarba!", "Minerva").as_deref(), Some(""));
        assert_eq!(after_wake_phrase("Hey Minerba check mail", "Minerva").as_deref(), Some("check mail"));

        // Ordinary phrases must NOT wake Minerva:
        assert_eq!(after_wake_phrase("never mind about that", "Minerva"), None);
        assert_eq!(after_wake_phrase("dinner is ready", "Minerva"), None);
        assert_eq!(after_wake_phrase("just give me a minute", "Minerva"), None);
        assert_eq!(after_wake_phrase("okay cool lets go", "Minerva"), None);
        assert_eq!(after_wake_phrase("open browser and search", "Minerva"), None);

        // Short words (< 5 phonetic chars) must not match via phonetic folding alone.
        assert_eq!(after_wake_phrase("bar", "war"), None);
    }
}

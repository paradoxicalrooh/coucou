// Live synced lyrics + word-by-word interpolation helper (no DOM).

export interface LyricWord {
  timeMs: number;
  text: string;
}

export interface LyricLine {
  timeMs: number;
  text: string;
  words: LyricWord[];
}

export interface TrackLyrics {
  trackKey: string;
  lines: LyricLine[];
  hasWordTimings: boolean;
  plainLyrics: string | null;
}

export interface ActiveLyric {
  lineIndex: number;
  wordIndex: number;
}

/**
 * Returns the active line index and active word index inside that line at `posMs`.
 * Returns `-1` when playback is before the first synced line.
 */
export function activeLyricAt(lyrics: TrackLyrics | null, posMs: number): ActiveLyric {
  if (!lyrics || lyrics.lines.length === 0) return { lineIndex: -1, wordIndex: -1 };
  const lines = lyrics.lines;
  let lo = 0;
  let hi = lines.length - 1;
  let lineIndex = -1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (lines[mid].timeMs <= posMs) {
      lineIndex = mid;
      lo = mid + 1;
    } else {
      hi = mid - 1;
    }
  }
  if (lineIndex < 0) return { lineIndex: -1, wordIndex: -1 };
  const words = lines[lineIndex].words;
  let wordIndex = -1;
  if (words.length > 0) {
    for (let i = 0; i < words.length; i++) {
      if (words[i].timeMs <= posMs) wordIndex = i;
      else break;
    }
  }
  return { lineIndex, wordIndex };
}

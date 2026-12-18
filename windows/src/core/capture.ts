// Capture card, screenshot, screen recorder & 30-day history helpers.

export interface CaptureItem {
  id: string;
  kind: "screenshot" | "recording";
  fileName: string;
  path: string;
  width: number;
  height: number;
  sizeBytes: number;
  createdAt: number;
}

export interface RecorderStatus {
  recording: boolean;
  elapsedSeconds: number;
  ffmpegFound: boolean;
  outputPath: string | null;
  error: string | null;
}

export function formatRecClock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const m = Math.floor(s / 60);
  const rem = s % 60;
  return `${String(m).padStart(2, "0")}:${String(rem).padStart(2, "0")}`;
}

export function formatBytes(bytes: number): string {
  if (!(bytes > 0)) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

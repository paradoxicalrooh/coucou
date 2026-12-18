// Pure Coucoudoro focus timer formatting & Phase 5 state types.

export type CoucoudoroPhase = "idle" | "work" | "shortBreak" | "longBreak";

export interface FocusTask {
  id: string;
  title: string;
  done: boolean;
  createdAt: number;
}

export interface StopwatchSnapshot {
  running: boolean;
  elapsedMs: number;
}

export interface FocusSnapshot {
  phase: CoucoudoroPhase;
  running: boolean;
  remainingSeconds: number;
  totalSeconds: number;
  round: number;
  roundsBeforeLongBreak: number;
  workMinutes: number;
  shortBreakMinutes: number;
  longBreakMinutes: number;
  tasks: FocusTask[];
  stopwatch: StopwatchSnapshot;
}

export interface BluetoothDeviceInfo {
  id: string;
  name: string;
  connected: boolean;
  batteryPercent: number | null;
  isAudio: boolean;
  kind: string;
}

export interface WinNotificationItem {
  id: number;
  appName: string;
  title: string;
  body: string;
  timestamp: number;
}

export interface ToastListenerStatus {
  available: boolean;
  accessStatus: string;
  reason: string | null;
}

export interface WeatherInfo {
  city: string;
  temperatureC: number;
  temperatureF: number;
  conditionCode: number;
  conditionLabel: string;
  windKmh: number;
  isDay: boolean;
  unit: string;
  fetchedAt: number;
}

export interface PrivacyIndicators {
  cameraActive: boolean;
  micActive: boolean;
  locationActive: boolean;
  cameraApps: string[];
  micApps: string[];
  locationApps: string[];
}

export interface NotchBanner {
  id: string;
  kind: "toast" | "bluetooth" | "focus";
  title: string;
  detail: string;
  badge?: string;
  accent?: string;
  until: number;
}

export function formatFocusClock(totalSeconds: number): string {
  const s = Math.max(0, Math.floor(totalSeconds));
  const m = Math.floor(s / 60);
  const rem = s % 60;
  return `${String(m).padStart(2, "0")}:${String(rem).padStart(2, "0")}`;
}

export function formatStopwatch(elapsedMs: number): string {
  const secs = Math.max(0, Math.floor(elapsedMs / 1000));
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  if (h > 0) {
    return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  }
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

export function focusProgress(snapshot: Pick<FocusSnapshot, "remainingSeconds" | "totalSeconds">): number {
  if (!(snapshot.totalSeconds > 0)) return 0;
  const elapsed = snapshot.totalSeconds - snapshot.remainingSeconds;
  return Math.max(0, Math.min(1, elapsed / snapshot.totalSeconds));
}

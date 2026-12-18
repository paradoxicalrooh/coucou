// Machine Vitals & Work Streak — port of MachineVitals.swift + WorkStreak.swift.
//
// Tracks agent activity timestamps in memory (20 min break resets streak; 2 h ->
// sleepy, 3 h -> very sleepy) and combines them with live CPU/RAM/battery samples
// to produce a compact hover line and Mochi tiredness/stress signals.

export interface VitalsInput {
  cpuPercent: number;
  memoryPercent: number;
  battery: { present: boolean; percent: number; isCharging: boolean } | null;
  userIdleSeconds: number;
}

export interface VitalsState {
  /** 0 (calm) .. 1 (overloaded / sweating). */
  cpuStress: number;
  /** 0 (plenty) .. 1 (memory pressure). */
  memoryStress: number;
  /** 0 (fresh) .. 1 (sleepy from low battery or long work streak). */
  tiredness: number;
  /** Short single-line summary for Mochi hover tooltip. */
  summary: string | null;
}

const BREAK_GAP_MS = 20 * 60 * 1000;
const SLEEPY_AFTER_MS = 2 * 3600 * 1000;
const VERY_SLEEPY_AFTER_MS = 3 * 3600 * 1000;

export class WorkStreak {
  private startMs: number | null = null;
  private lastMs: number | null = null;

  activity(nowMs: number, userIdleSeconds: number): void {
    if (!this.isGoing(nowMs, userIdleSeconds)) {
      this.startMs = nowMs;
    }
    this.lastMs = nowMs;
  }

  tiredness(nowMs: number, userIdleSeconds: number): number {
    if (!this.isGoing(nowMs, userIdleSeconds) || this.startMs == null) {
      this.startMs = null;
      this.lastMs = null;
      return 0;
    }
    const worked = nowMs - this.startMs;
    if (worked >= VERY_SLEEPY_AFTER_MS) return 1;
    if (worked >= SLEEPY_AFTER_MS) return 0.7;
    return 0;
  }

  private isGoing(nowMs: number, userIdleSeconds: number): boolean {
    if (this.startMs == null || this.lastMs == null) return false;
    return nowMs - this.lastMs < BREAK_GAP_MS && userIdleSeconds * 1000 < BREAK_GAP_MS;
  }
}

export class MachineVitalsTracker {
  private busySamples = 0;
  private streak = new WorkStreak();

  recordAgentWork(nowMs = Date.now(), userIdleSeconds = 0): void {
    this.streak.activity(nowMs, userIdleSeconds);
  }

  evaluate(stats: VitalsInput | null, enabled: boolean, nowMs = Date.now()): VitalsState {
    if (!enabled || !stats) {
      this.busySamples = 0;
      return { cpuStress: 0, memoryStress: 0, tiredness: 0, summary: null };
    }
    this.busySamples = stats.cpuPercent >= 80 ? this.busySamples + 1 : 0;
    const cpuStress = this.busySamples >= 2 ? Math.min(1, (stats.cpuPercent - 70) / 30) : 0;
    const memoryStress = stats.memoryPercent >= 88 ? Math.min(1, (stats.memoryPercent - 80) / 20) : 0;

    let batteryTired = 0;
    if (stats.battery && stats.battery.present && !stats.battery.isCharging && stats.battery.percent < 20) {
      batteryTired = stats.battery.percent < 10 ? 1 : 0.7;
    }
    const streakTired = this.streak.tiredness(nowMs, stats.userIdleSeconds);
    const tiredness = Math.max(batteryTired, streakTired);

    const parts: string[] = [];
    if (cpuStress > 0) parts.push(`CPU ${Math.round(stats.cpuPercent)}%`);
    if (memoryStress > 0) parts.push(`RAM ${Math.round(stats.memoryPercent)}%`);
    if (batteryTired > 0 && stats.battery) parts.push(`Bat ${stats.battery.percent}%`);

    return {
      cpuStress,
      memoryStress,
      tiredness,
      summary: parts.length > 0 ? parts.join(" · ") : null,
    };
  }
}

export const MachineVitals = new MachineVitalsTracker();

// ASCII Mochi renderer & Terminal theme grid — ported from origin/terminal-theme
// (`NotchBuddy/Sources/App/AsciiMochi.swift`).

import type { BotStateName } from "../core/layout";
import type { RGB } from "./engine";

export type AsciiMood = "idle" | "working" | "thinking" | "approval" | "finished" | "sleeping";

export type GlitchKind = "shift" | "scramble" | "invert" | "tear" | "dissolve" | "stretch";
const GLITCH_KINDS: readonly GlitchKind[] = ["shift", "scramble", "invert", "tear", "dissolve", "stretch"];

const RAMP = " .,:;-=+*#%@";
const NOISE = "#$%&@!?/\\|<>01=+*";

export class AsciiGrid {
  readonly cols: number;
  readonly rows: number;
  readonly chars: string[];
  readonly tints: (string | null)[];

  constructor(cols: number, rows: number) {
    this.cols = Math.max(1, cols);
    this.rows = Math.max(1, rows);
    const total = this.cols * this.rows;
    this.chars = new Array(total).fill(" ");
    this.tints = new Array(total).fill(null);
  }

  char(i: number, j: number): string {
    if (i < 0 || i >= this.cols || j < 0 || j >= this.rows) return " ";
    return this.chars[j * this.cols + i];
  }

  put(i: number, j: number, ch: string, tint: string | null = null) {
    if (i < 0 || i >= this.cols || j < 0 || j >= this.rows) return;
    const idx = j * this.cols + i;
    this.chars[idx] = ch;
    this.tints[idx] = tint;
  }

  line(j: number): string {
    if (j < 0 || j >= this.rows) return "";
    return this.chars.slice(j * this.cols, (j + 1) * this.cols).join("");
  }

  get text(): string {
    const lines: string[] = [];
    for (let j = 0; j < this.rows; j++) lines.push(this.line(j));
    return lines.join("\n");
  }

  shiftRow(j: number, by: number) {
    if (j < 0 || j >= this.rows || by === 0) return;
    const rowC = this.chars.slice(j * this.cols, (j + 1) * this.cols);
    const rowT = this.tints.slice(j * this.cols, (j + 1) * this.cols);
    for (let i = 0; i < this.cols; i++) {
      const src = i - by;
      const valid = src >= 0 && src < this.cols;
      this.chars[j * this.cols + i] = valid ? rowC[src] : " ";
      this.tints[j * this.cols + i] = valid ? rowT[src] : null;
    }
  }

  copyRow(from: number, to: number) {
    if (from < 0 || from >= this.rows || to < 0 || to >= this.rows || from === to) return;
    for (let i = 0; i < this.cols; i++) {
      this.chars[to * this.cols + i] = this.chars[from * this.cols + i];
      this.tints[to * this.cols + i] = this.tints[from * this.cols + i];
    }
  }

  mapChars(fn: (i: number, j: number, ch: string) => string) {
    for (let j = 0; j < this.rows; j++) {
      for (let i = 0; i < this.cols; i++) {
        const idx = j * this.cols + i;
        this.chars[idx] = fn(i, j, this.chars[idx]);
      }
    }
  }
}

export function asciiHash(a: number, b: number, c: number): number {
  let h = Math.imul(a | 0, 374_761_393) >>> 0;
  h = (h + Math.imul(b | 0, 668_265_263)) >>> 0;
  h = (h + Math.imul(c | 0, 2_246_822_519)) >>> 0;
  h = Math.imul(h ^ (h >>> 13), 1_274_126_177) >>> 0;
  return (h & 0xffff) / 0xffff;
}

export function asciiRowsForCols(cols: number): number {
  return Math.max(4, Math.round(Math.max(8, cols) * 0.6 * 0.86));
}

export function mapBotStateToAsciiMood(state: BotStateName): AsciiMood {
  switch (state) {
    case "working":
    case "searching":
      return "working";
    case "thinking":
      return "thinking";
    case "approval":
    case "question":
    case "error":
    case "ratelimit":
    case "dizzy":
      return "approval";
    case "finished":
      return "finished";
    case "sleeping":
      return "sleeping";
    default:
      return "idle";
  }
}

export function asciiGlitch(
  mood: AsciiMood,
  t: number,
  rows: number,
): { kind: GlitchKind; row: number; k: number } | null {
  if (mood === "finished" || mood === "sleeping") return null;
  const win = mood === "approval" ? 0.7 : mood === "working" || mood === "thinking" ? 1.6 : 3.2;
  const slot = Math.floor(t / win);
  const local = t - slot * win;
  const dur = 0.08 + asciiHash(slot, 1, 7) * 0.22;
  const start = asciiHash(slot, 2, 7) * (win - dur);
  if (local < start || local >= start + dur) return null;
  if (asciiHash(slot, 3, 7) <= 0.25) return null;
  const kind = GLITCH_KINDS[Math.min(5, Math.floor(asciiHash(slot, 4, 7) * 6))];
  const row = Math.min(rows - 1, Math.floor(asciiHash(slot, 5, 7) * rows));
  const k = asciiHash(slot, 6, 7) < 0.5 ? -2 : 2;
  return { kind, row, k };
}

export function asciiMochiFrame(
  mood: AsciiMood,
  t: number,
  cols: number,
  rows?: number,
  look?: number,
): AsciiGrid {
  const W = Math.max(8, cols);
  const H = rows ?? asciiRowsForCols(W);
  const grid = new AsciiGrid(W, H);

  let sy = 1 + 0.035 * Math.sin(t * 1.8);
  let bob = 0;
  let lookX = look ?? 0.18 * Math.sin(t * 0.7);
  let open = (t * 1000) % 3700 < 130 ? 0.08 : 1.0;
  let happy = false;
  switch (mood) {
    case "finished":
      happy = true;
      bob = -0.05 * Math.abs(Math.sin(t * 6));
      break;
    case "approval":
      bob = -0.08 * Math.abs(Math.sin(t * 9));
      lookX = 0;
      break;
    case "thinking":
      lookX = look ?? 0.35;
      break;
    case "working":
      lookX = look ?? 0.3 * Math.sin(t * 2.6);
      break;
    case "sleeping":
      open = 0.05;
      sy = 1 + 0.05 * Math.sin(t * 1.1);
      lookX = 0;
      break;
    case "idle":
      break;
  }

  const scan = (Math.floor(t * 9) % (H + 4)) - 2;
  const shutBand = Math.max(0.07, 1 / (H * 0.84 * sy));
  for (let j = 0; j < H; j++) {
    for (let i = 0; i < W; i++) {
      const x = (((i + 0.5) / W) * 2 - 1) / 0.9;
      const y = ((((j + 0.5) / H) * 2 - 1) - bob) / (0.84 * sy);
      const v = Math.pow(Math.abs(x), 2.7) + Math.pow(Math.abs(y), 2.7);
      if (v >= 1) continue;
      let shade = 0.98 - 0.32 * ((y + 1) / 2) - 0.12 * ((x + 1) / 2);
      if (v > 0.8) shade *= 0.62;
      const idx = Math.max(1, Math.min(RAMP.length - 1, Math.floor(shade * (RAMP.length - 1))));
      let ch = RAMP[idx];
      for (const sd of [-1, 1]) {
        const ex = sd * 0.34 + lookX * 0.25;
        const ey = 0.08;
        const dx = (x - ex) / 0.11;
        if (Math.abs(dx) >= 1) continue;
        if (happy) {
          const arc = ey - 0.16 * (1 - dx * dx);
          if (Math.abs(y - arc) < 0.09) ch = " ";
        } else if (Math.abs(y - ey) < 0.24 * open) {
          ch = " ";
        } else if (open < 0.2 && Math.abs(y - ey) < shutBand) {
          ch = "_";
        }
      }
      if (mood === "thinking" && ch !== " " && ch !== "_") {
        const c = (Math.floor(t * 8) + i * 7 + j * 13) >>> 0;
        if ((Math.imul(c, 2_654_435_761) >>> 0) % 3 === 0) ch = "1";
        else if ((c >>> 3) & 1) ch = "0";
      }
      if (mood === "working" && j === scan && ch !== " ") ch = "█";
      grid.put(i, j, ch);
    }
  }

  const g = asciiGlitch(mood, t, H);
  if (g) {
    const f = Math.floor(t * 15);
    switch (g.kind) {
      case "shift":
        for (let j = g.row; j < Math.min(H, g.row + 3); j++) grid.shiftRow(j, g.k);
        break;
      case "scramble":
        grid.mapChars((i, j, c) =>
          c === " " || asciiHash(i, j, f) >= 0.18
            ? c
            : NOISE[Math.floor(asciiHash(j, i, f) * NOISE.length) % NOISE.length],
        );
        break;
      case "invert":
        grid.mapChars((_i, _j, c) => (c === " " ? "░" : " "));
        break;
      case "tear":
        for (let j = g.row + 1; j < Math.min(H, g.row + 2 + Math.abs(g.k)); j++) {
          grid.copyRow(g.row, j);
        }
        break;
      case "dissolve":
        grid.mapChars((i, j, c) => (c !== " " && asciiHash(i, j, f) < 0.35 ? " " : c));
        break;
      case "stretch": {
        const k = Math.abs(g.k);
        const snap = [...grid.chars];
        grid.mapChars((i, j) => {
          const si = Math.floor(i / (1 + k * 0.15));
          return si >= 0 && si < grid.cols ? snap[j * grid.cols + si] : " ";
        });
        break;
      }
    }
  }

  if (mood === "approval" && Math.floor(t * 7) % 4 === 0) {
    grid.mapChars((_i, _j, c) => (c === "@" || c === "%" ? "!" : c));
  }

  return grid;
}

export function drawAsciiMochi(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  state: BotStateName,
  tSec: number,
  lookX: number,
  tintRgb: RGB | null,
) {
  const mood = mapBotStateToAsciiMood(state);
  const cols = w < 24 ? 10 : w < 44 ? 14 : 18;
  const rows = asciiRowsForCols(cols);
  const grid = asciiMochiFrame(mood, tSec, cols, rows, lookX);

  const diameter = w * 0.62;
  const cw = diameter / cols;
  const ch = cw / 0.6;
  const startX = (w - diameter) / 2;
  const startY = (h - rows * ch) / 2;

  const color = tintRgb
    ? `rgb(${Math.round(tintRgb[0] * 255)}, ${Math.round(tintRgb[1] * 255)}, ${Math.round(tintRgb[2] * 255)})`
    : mood === "approval"
      ? "#fbbf24"
      : mood === "working"
        ? "#60a5fa"
        : mood === "thinking"
          ? "#a78bfa"
          : mood === "finished"
            ? "#34d399"
            : "#e5e7eb";

  ctx.save();
  ctx.fillStyle = color;
  ctx.font = `700 ${Math.max(5, ch * 0.92).toFixed(1)}px "JetBrains Mono", "Cascadia Mono", Consolas, monospace`;
  ctx.textBaseline = "top";
  for (let j = 0; j < grid.rows; j++) {
    ctx.fillText(grid.line(j), startX, startY + j * ch);
  }
  ctx.restore();
}

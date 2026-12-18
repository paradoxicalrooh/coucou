// Plan usage in the island: the Claude and Codex pills in the header and the
// card behind each. Same behaviour as ClaudePlanHeaderPill, ClaudePlanCardView
// and CodexPlanCardView on the Mac; the numbers and labels come from
// core/plan.ts.
//
// The pills sit in the header's right side, before the gear, on the overview
// only, Claude first. Clicking one puts its card in place of the overview's
// left card (clicking it again, or the other pill, closes or swaps it), and
// Mochi wears the plan's colour while it is open. It closes when the view, the
// mode or the focused pill changes.

import { Bridge } from "../core/bridge";
import {
  PLAN_TEXT, antigravityIsStale, antigravityPlanColor, antigravitySubtitle, claudeSubtitle,
  codexIsStale, codexResetsLabel, codexSubtitle, dominantPct, effectivePct,
  parseAntigravityPlan, parseCodexPlan, pillLabel, planColor, resetLabel,
  type AntigravityPlanUsage, type CodexPlanUsage, type PlanUsage, type PlanWindow,
} from "../core/plan";
import { State } from "../core/state";
import { clear, dot, h, svg } from "./dom";
import { ICONS } from "./icons";
import { language, tl } from "../i18n/i18n";

export type PlanKind = "claude" | "codex" | "antigravity";

/** The Claude pill is in the header: overview, turned on, relay in. */
export function claudePillVisible(): boolean {
  const s = State.settings;
  return State.view === "overview" && s.showPlanInNotch && s.planRelayInstalled;
}

/** The compact island's Claude plan gauge: compact mode, turned on, relay in. */
export function claudeCompactPillVisible(): boolean {
  const s = State.settings;
  return State.mode === "compact" && s.showPlanInCompactIsland && s.planRelayInstalled;
}

/** The Codex pill is in the header: overview, turned on (nothing to install). */
export function codexPillVisible(): boolean {
  return State.view === "overview" && State.settings.showCodexPlanInNotch;
}

/** The Antigravity pill is in the header: overview, turned on (uses `agy --print /usage`). */
export function antigravityPillVisible(): boolean {
  return State.view === "overview" && State.settings.showAntigravityPlanInNotch;
}

/** A plan card is open and its pill (header or compact) is enabled. */
export function planCardOpen(): boolean {
  if (!State.showingPlanDetail) return false;
  if (State.planDetailKind === "codex") return codexPillVisible();
  if (State.planDetailKind === "antigravity") return antigravityPillVisible();
  const s = State.settings;
  return State.view === "overview" && (s.showPlanInNotch || s.showPlanInCompactIsland) && s.planRelayInstalled;
}

const claudeColor = (now = Date.now()) => planColor(dominantPct(State.planUsage, now));
const codexColor = (now = Date.now()) => planColor(dominantPct(State.codexPlanUsage, now));
const agyColor = (now = Date.now()) => antigravityPlanColor(dominantPct(State.antigravityPlanUsage, now));

/** The colour of the open card's plan, which Mochi wears while it is open. */
export function openPlanColor(): string {
  if (State.planDetailKind === "codex") return codexColor();
  if (State.planDetailKind === "antigravity") return agyColor();
  return claudeColor();
}

/** Closes the plan card (view, mode or focus changed). */
export function closePlanCard(): void {
  State.showingPlanDetail = false;
}

// ── Claude numbers ────────────────────────────────────────────────────────────

const STORE_KEY = "coucou.claudePlanUsage";

/** New numbers from the status line; kept so they survive a restart, as on the Mac. */
export function setClaudePlanUsage(usage: PlanUsage): void {
  const prev = State.planUsage;
  const same = JSON.stringify([prev?.fiveHour, prev?.sevenDay]) === JSON.stringify([usage.fiveHour, usage.sevenDay]);
  State.planUsage = usage;
  if (!same) {
    try {
      window.localStorage?.setItem(STORE_KEY, JSON.stringify(usage));
    } catch {
      // Storage off or full: the numbers just will not outlive this run.
    }
  }
  // The relay calls in with every Claude Code update: a hidden island is only
  // woken when the numbers actually moved.
  if (!same || State.mode === "expanded") State.notify();
}

/** The last numbers seen, if any were kept. */
export function storedClaudePlanUsage(): string | null {
  try {
    return window.localStorage?.getItem(STORE_KEY) ?? null;
  } catch {
    return null;
  }
}

// ── Codex numbers ─────────────────────────────────────────────────────────────

let codexInFlight = false;

/**
 * Asks Codex again when the numbers are missing or older than a minute. Only
 * from the pill (shown or clicked), never on a timer, and never while paused:
 * `codex app-server` talks to Codex's own service.
 */
export function refreshCodexPlanUsage(): void {
  if (codexInFlight || State.paused || !codexIsStale(State.codexPlanUsage)) return;
  codexInFlight = true;
  void Bridge.codexPlanUsage()
    .then((result) => {
      const usage = parseCodexPlan(result);
      if (usage) {
        State.codexPlanUsage = usage;
        State.notify();
      }
    })
    .finally(() => {
      codexInFlight = false;
    });
}

let agyInFlight = false;

/** Asks Antigravity (`agy --print /usage`) when numbers are missing or older than 3 minutes. */
export function refreshAntigravityPlanUsage(): void {
  if (agyInFlight || State.paused || !antigravityIsStale(State.antigravityPlanUsage)) return;
  agyInFlight = true;
  void Bridge.antigravityPlanUsage()
    .then((result) => {
      const usage = parseAntigravityPlan(result);
      if (usage) {
        State.antigravityPlanUsage = usage;
        State.notify();
      }
    })
    .finally(() => {
      agyInFlight = false;
    });
}

// ── Pill ──────────────────────────────────────────────────────────────────────

export interface PlanPill {
  el: HTMLElement;
  sync(): void;
}

/** One pill: colour dot and label, lit while hovered or while its card is open. */
export function buildPlanPill(target: boolean | PlanKind): PlanPill {
  const kind: PlanKind = typeof target === "string" ? target : target ? "codex" : "claude";
  const label = h("span", { class: "plan-pill-label" });
  const dotEl = h("i", { class: "plan-pill-dot" });
  const isOpen = () => State.showingPlanDetail && State.planDetailKind === kind;
  const title =
    kind === "codex"
      ? tl("Codex plan usage")
      : kind === "antigravity"
        ? tl("Antigravity plan usage")
        : tl("Claude plan usage");
  const el = h("button", {
    class: "plan-pill",
    title,
    onclick: () => {
      const open = isOpen();
      State.planDetailKind = kind;
      State.showingPlanDetail = !open;
      if (kind === "codex") refreshCodexPlanUsage();
      if (kind === "antigravity") refreshAntigravityPlanUsage();
      State.notify();
    },
  }, dotEl, label);
  return {
    el,
    sync() {
      const color =
        kind === "codex"
          ? codexColor()
          : kind === "antigravity"
            ? agyColor()
            : claudeColor();
      el.style.setProperty("--plan", color);
      el.classList.toggle("active", isOpen());
      dotEl.style.background = color;
      label.textContent =
        kind === "codex"
          ? pillLabel("Codex", State.codexPlanUsage)
          : kind === "antigravity"
            ? pillLabel("Agy", State.antigravityPlanUsage)
            : pillLabel("Claude", State.planUsage);
    },
  };
}

// ── Card ──────────────────────────────────────────────────────────────────────

function gaugeRow(
  label: string,
  w: PlanWindow | undefined,
  weekly: boolean,
  now: number,
  colorFn: (pct: number | null) => string = planColor,
  resetFallback?: string,
): HTMLElement {
  const row = h("div", { class: "plan-row" }, h("span", { class: "plan-label", text: label }));
  if (!w) {
    row.append(h("span", { class: "plan-none", text: PLAN_TEXT.none }));
    return row;
  }
  const pct = effectivePct(w, now);
  const fill = h("i", { class: "plan-fill" });
  fill.style.width = `${pct}%`;
  fill.style.background = colorFn(pct);
  const resetText = Number.isFinite(w.resetsAt) ? resetLabel(w, weekly, now) : (resetFallback ?? PLAN_TEXT.none);
  row.append(
    h("span", { class: "plan-bar" }, fill),
    h("span", { class: "plan-pct", text: `${Math.round(pct)}%` }),
    h("span", { class: "plan-reset-icon" }, svg(ICONS.arrowClockwise, 8, { stroke: 2.6 })),
    h("span", { class: "plan-reset", text: resetText }),
  );
  return row;
}

function head(color: string, title: string, subtitle: string): HTMLElement {
  return h("div", { class: "plan-head" },
    dot(color, 7),
    h("span", { class: "plan-title", text: title }),
    h("span", { class: "plan-sub", text: subtitle }),
  );
}

/** The card that stands in for the overview's left card while a pill is open. */
export class PlanCard {
  readonly el = h("div", { class: "plan-card" });
  private key = "";

  /** Re-renders when the numbers change, or every 30 s for the countdowns. */
  sync(now = Date.now()) {
    const kind = State.planDetailKind;
    const u =
      kind === "codex"
        ? State.codexPlanUsage
        : kind === "antigravity"
          ? State.antigravityPlanUsage
          : State.planUsage;
    const key = `${language()}|${kind}|${JSON.stringify(u)}|${Math.floor(now / 30_000)}`;
    if (key === this.key) return;
    this.key = key;
    clear(this.el);
    if (kind === "codex") this.drawCodex(State.codexPlanUsage, now);
    else if (kind === "antigravity") this.drawAntigravity(State.antigravityPlanUsage, now);
    else this.drawClaude(State.planUsage, now);
  }

  private drawClaude(u: PlanUsage | null, now: number) {
    this.el.append(
      head(claudeColor(now), PLAN_TEXT.claudeTitle, claudeSubtitle(u, now)),
      h("div", { class: "plan-rows" },
        gaugeRow(PLAN_TEXT.fiveHours, u?.fiveHour, false, now),
        gaugeRow(PLAN_TEXT.week, u?.sevenDay, true, now),
      ),
    );
  }

  private drawCodex(u: CodexPlanUsage | null, now: number) {
    const rows = h("div", { class: "plan-rows" });
    // Codex plans without a 5-hour window show the week alone, as on the Mac.
    if (u?.fiveHour) rows.append(gaugeRow(PLAN_TEXT.fiveHours, u.fiveHour, false, now));
    rows.append(
      gaugeRow(PLAN_TEXT.week, u?.sevenDay, true, now),
      h("div", { class: "plan-row" },
        h("span", { class: "plan-label", text: PLAN_TEXT.resets }),
        h("span", { class: "plan-credits", text: codexResetsLabel(u) }),
      ),
    );
    this.el.append(head(codexColor(now), PLAN_TEXT.codexTitle, codexSubtitle(u, now)), rows);
  }

  private drawAntigravity(u: AntigravityPlanUsage | null, now: number) {
    this.el.append(
      head(agyColor(now), PLAN_TEXT.antigravityTitle, antigravitySubtitle(u, now)),
      h("div", { class: "plan-rows" },
        gaugeRow(PLAN_TEXT.fiveHours, u?.fiveHour, false, now, antigravityPlanColor, u?.fiveHour?.resetText),
        gaugeRow(PLAN_TEXT.week, u?.sevenDay, true, now, antigravityPlanColor, u?.sevenDay?.resetText),
      ),
    );
  }
}

// The desktop Mochi's own window (mochi.html): draws him, and turns clicks and
// drags on him into pokes, flights home, the wardrobe and a new spot. Port of
// DesktopBotView + the mouse half of DesktopMochiController (DesktopMochi.swift).
//
// What he shows comes from the island (DESKTOP_EVENTS.state), where he is from
// Rust. The page draws only while the window is on screen, at 30 fps awake
// like the Mac, and a few frames a second asleep — with no cursor polling at
// all while he sleeps.

import { Bridge, emitToWindow, onEvent, type DesktopMode } from "../core/bridge";
import { FlowBridge, type PillState, type VoiceView } from "../core/flow";
import type { WinNotificationItem } from "../core/focus";
import type { BotEmoteName } from "../core/layout";
import { Sound } from "../core/sound";
import { t } from "../i18n/i18n";
import { BotEngine } from "../mochi/engine";
import {
  DESKTOP_EVENTS, DOUBLE_CLICK_MS, DRAG_THRESHOLD, PANEL_SIZE, agentActive, gaze, isOverBody,
  layerDragTopLeft, lookOrigin, pointerDistance, shouldSleep, windowDragTopLeft,
  type DesktopSnapshot, type Point,
} from "../mochi/desktop-logic";

const ISLAND = "island";

/**
 * Width Mochi is drawn at. The engine's body radius is 0.3 × width, so this
 * gives the 28.8 px body the hit test uses, and leaves room around him for
 * hats, hands and hearts inside the 120 px window.
 */
const DRAW_W = PANEL_SIZE * 0.8;
const SIDE = (PANEL_SIZE - DRAW_W) / 2;
/** Frame pacing: TimelineView(minimumInterval: 1/30) awake; asleep, barely. */
const AWAKE_FRAME_MS = 1000 / 30;
const ASLEEP_FRAME_MS = 250;

class DesktopMochi {
  private engine = new BotEngine();
  private canvas: HTMLCanvasElement;
  private mode: DesktopMode = "off";

  private snap: DesktopSnapshot = {
    state: "idle", outfit: "none", soundEnabled: true, soundVolume: 0.12, paused: false, dancing: false,
  };

  private visible = false;
  private asleep = false;
  /** Whether the island has told us anything yet. */
  private informed = false;
  private lastAgentActive = performance.now();
  /** Pointer in window coordinates, and when the page last heard of it. */
  private cursor: Point | null = null;
  private lastPointer = -Infinity;

  private timer: number | null = null;
  private lastDraw = 0;

  /** Canvas offset inside the window: non-zero only in a layer-shell drag. */
  private offset: Point = { x: 0, y: 0 };
  private press: { client: Point; screen: Point } | null = null;
  private dragging = false;
  /** Window's top-left corner when the drag began (mode's space). */
  private dragOrigin: Point | null = null;
  private dragTopLeft: Point | null = null;
  private moveFrame = false;
  private pokeTimer: number | null = null;

  /** Proactive placard state (Voice pill handoff + Windows notifications). */
  private placardEl: HTMLElement | null = document.getElementById("placard");
  private placardSide: "left" | "right" = "left";
  private voice: VoiceView | null = null;
  private notif: WinNotificationItem | null = null;
  private notifTimer: number | null = null;
  private notifHovered = false;
  private menuOpen = false;
  private bandEls: HTMLElement[] = [];
  private voiceCard: {
    el: HTMLElement;
    chip: HTMLElement;
    btn: HTMLButtonElement;
    heard: HTMLElement;
    action: HTMLElement;
    answer: HTMLElement;
    bars: HTMLElement[];
  } | null = null;

  constructor(canvas: HTMLCanvasElement) {
    this.canvas = canvas;
    const dpr = this.dpr();
    canvas.width = Math.round(PANEL_SIZE * dpr);
    canvas.height = Math.round(PANEL_SIZE * dpr);
    this.engine.particleOverhang = 0;
    this.engine.setState("idle", true);
    // Three pokes: dizzy, and the island shows the confused view (as on macOS).
    this.engine.onDizzy = () => void emitToWindow(ISLAND, DESKTOP_EVENTS.dizzy);
    this.wireInput();
  }

  async start() {
    void Sound.preload();
    const info = await Bridge.desktopInfo();
    if (info) this.mode = info.mode;

    await onEvent<DesktopSnapshot>(DESKTOP_EVENTS.state, (s) => this.onSnapshot(s));
    await onEvent<{ emote: BotEmoteName; duration: number }>(DESKTOP_EVENTS.emote, (e) => {
      this.lastAgentActive = performance.now();
      this.wake();
      this.engine.triggerEmote(e.emote, e.duration);
      this.schedule();
    });
    await onEvent<Point>(DESKTOP_EVENTS.cursor, (p) => this.notePointer(p));
    await onEvent<boolean>(DESKTOP_EVENTS.visible, (on) => this.setVisible(on));
    await onEvent<string>(DESKTOP_EVENTS.flight, (kind) => {
      // He fades in on the way out of the island (alphaValue 0 → 1 on macOS).
      if (kind !== "out") return;
      this.canvas.style.transition = "none";
      this.canvas.style.opacity = "0";
      void this.canvas.offsetWidth;
      this.canvas.style.transition = "";
      this.canvas.style.opacity = "1";
    });
    await onEvent<"left" | "right">("desktop-side", (side) => {
      this.placardSide = side === "right" ? "right" : "left";
      this.applySide();
      this.reportHot();
    });
    await onEvent<PillState>("pill-state", (ps) => {
      this.voice = ps?.voice ?? null;
      if (this.voice) {
        this.lastAgentActive = performance.now();
        this.wake();
        this.engine.setState(this.voice.phase === "thinking" ? "thinking" : "idle");
      }
      this.renderPlacard();
    });
    await onEvent<number[]>("pill-bands", (levels) => {
      if (!Array.isArray(levels)) return;
      for (let i = 0; i < this.bandEls.length && i < levels.length; i++) {
        const h = 3 + Math.round(Math.max(0, Math.min(1, levels[i])) * 12);
        this.bandEls[i].style.height = `${h}px`;
      }
    });
    await onEvent<WinNotificationItem>("win-notification", (item) => {
      if (!item) return;
      this.showNotification(item);
    });
    await onEvent<{ summary: string; alerts?: string[] }>("startup-scan", (report) => {
      if (!report?.summary) return;
      const body = report.alerts && report.alerts.length > 0
        ? report.alerts.slice(0, 2).join(" · ")
        : t("All vitals look healthy.");
      this.showNotification({
        id: Date.now(),
        appName: t("System Check"),
        title: report.summary,
        body,
        timestamp: Date.now(),
      });
    });
    this.applySide();
    await emitToWindow(ISLAND, DESKTOP_EVENTS.ready);
  }

  // ── State ───────────────────────────────────────────────────────────────────

  private onSnapshot(s: DesktopSnapshot) {
    this.snap = s;
    this.informed = true;
    Sound.setEnabled(s.soundEnabled);
    Sound.setVolume(s.soundVolume);
    if (agentActive(s.state)) this.lastAgentActive = performance.now();
    if (!this.asleep) this.engine.setState(s.state);
    this.updateSleep(performance.now());
    this.schedule();
  }

  private setVisible(on: boolean) {
    this.visible = on;
    if (on) {
      // The two pages may have started in either order: ask again if needed.
      if (!this.informed) void emitToWindow(ISLAND, DESKTOP_EVENTS.ready);
      // Landing counts as something going on: he looks around for a while.
      this.lastAgentActive = performance.now();
      this.asleep = false;
      this.engine.setState(this.snap.state, true);
      this.engine.setCharacter((this.snap as { botCharacter?: "mochi" | "visor" }).botCharacter ?? "mochi");
      this.engine.setOutfit(this.snap.outfit, false);
      this.schedule();
      return;
    }
    this.cancelPoke();
    this.press = null;
    this.dragging = false;
    this.menuOpen = false;
    this.clearNotifTimer();
    this.setOffset({ x: 0, y: 0 });
    this.renderPlacard();
    if (this.timer != null) window.clearTimeout(this.timer);
    this.timer = null;
    Sound.idle();
  }

  private updateSleep(now: number) {
    if (!this.visible) return;
    // Dancing keeps him up: asleep he would bounce at a few frames a second.
    if (this.snap.dancing && !this.snap.paused) this.lastAgentActive = now;
    const distance = pointerDistance(this.mode === "poll", this.cursor, now - this.lastPointer);
    const sleep =
      !this.dragging &&
      (this.snap.paused || shouldSleep((now - this.lastAgentActive) / 1000, distance));
    if (sleep === this.asleep) return;
    this.asleep = sleep;
    this.engine.setState(sleep ? "sleeping" : this.snap.state);
    // Asleep, Rust stops the cursor poll; his whole little window then listens
    // for the pointer, and the first move over it wakes him.
    void Bridge.desktopSetAsleep(sleep);
    if (sleep) Sound.idle();
    this.schedule();
  }

  private wake() {
    if (!this.asleep) return;
    this.updateSleep(performance.now());
  }

  /** Pointer in window coordinates: his eyes, and waking up. */
  private notePointer(p: Point) {
    this.cursor = p;
    this.lastPointer = performance.now();
    if (this.asleep) this.wake();
    this.schedule();
  }

  // ── Frames ──────────────────────────────────────────────────────────────────

  private schedule() {
    if (this.timer != null || !this.visible) return;
    const wait = this.asleep ? ASLEEP_FRAME_MS : AWAKE_FRAME_MS;
    const due = Math.max(0, this.lastDraw + wait - performance.now());
    this.timer = window.setTimeout(() => {
      // Awake, frames line up with the display; asleep, a timer is enough.
      if (this.asleep) {
        this.timer = null;
        this.frame(performance.now());
      } else {
        requestAnimationFrame((t) => {
          this.timer = null;
          this.frame(t);
        });
      }
    }, due);
  }

  private frame(now: number) {
    if (!this.visible) return;
    const dt = Math.min(0.05, Math.max(0, (now - this.lastDraw) / 1000));
    this.lastDraw = now;
    this.updateSleep(now);
    this.draw(dt, now);
    this.schedule();
  }

  private draw(dt: number, now: number) {
    const ctx = this.canvas.getContext("2d");
    if (!ctx) return;
    const engine = this.engine;
    engine.setCharacter((this.snap as { botCharacter?: "mochi" | "visor" }).botCharacter ?? "mochi");
    engine.setOutfit(this.snap.outfit, true);
    if (!this.asleep) {
      // Windows: the global cursor. Linux: only while the pointer is over him.
      const fresh = this.mode === "poll" || now - this.lastPointer < 1500;
      const g = this.cursor && fresh ? gaze(lookOrigin(0, 0), this.cursor) : { lookX: 0, lookY: 0 };
      engine.lookX = g.lookX;
      engine.lookY = g.lookY;
    }
    // Dances while Spotify plays, by the compact island's rules.
    engine.setDancing(this.snap.dancing && !this.asleep);
    engine.update(dt);
    const dpr = this.dpr();
    // Dragged onto a monitor of another scale, the bitmap follows the ratio.
    if (this.canvas.width !== Math.round(PANEL_SIZE * dpr)) {
      this.canvas.width = Math.round(PANEL_SIZE * dpr);
      this.canvas.height = Math.round(PANEL_SIZE * dpr);
    }
    ctx.setTransform(dpr, 0, 0, dpr, SIDE * dpr, 0);
    ctx.clearRect(-SIDE, 0, PANEL_SIZE, PANEL_SIZE);
    ctx.save();
    engine.applyDance(ctx, DRAW_W, PANEL_SIZE);
    engine.draw(ctx, DRAW_W, PANEL_SIZE);
    ctx.restore();
  }

  private dpr(): number {
    return Math.min(2, window.devicePixelRatio || 1);
  }

  // ── Input ───────────────────────────────────────────────────────────────────

  private anchorX(): number {
    return this.placardSide === "right" ? 0 : 300;
  }

  private applySide() {
    this.canvas.style.left = `${this.anchorX() + this.offset.x}px`;
    this.canvas.style.top = `${20 + this.offset.y}px`;
    if (this.placardEl) this.placardEl.className = this.placardSide;
  }

  private clearNotifTimer() {
    if (this.notifTimer != null) {
      window.clearTimeout(this.notifTimer);
      this.notifTimer = null;
    }
  }

  private showNotification(item: WinNotificationItem) {
    this.notif = item;
    this.lastAgentActive = performance.now();
    this.wake();
    this.clearNotifTimer();
    const scheduleHide = () => {
      this.notifTimer = window.setTimeout(() => {
        if (this.notifHovered) {
          scheduleHide();
          return;
        }
        this.notif = null;
        this.renderPlacard();
      }, 5000);
    };
    scheduleHide();
    this.renderPlacard();
  }

  private smartMode(): "listening" | "muted" | "paused" | "stopped" {
    const v = this.voice;
    if (!v) return "stopped";
    if (v.paused || v.phase === "paused") return "paused";
    if (v.muted) return "muted";
    return "listening";
  }

  private tailCaption(text: string, maxChars: number): string {
    const chars = Array.from(text);
    if (chars.length <= maxChars) return text;
    const slice = chars.slice(chars.length - maxChars).join("");
    const firstSpace = slice.indexOf(" ");
    const clean = firstSpace > 0 && firstSpace < 18 ? slice.slice(firstSpace + 1) : slice;
    return `…${clean}`;
  }

  private renderPlacard() {
    const host = this.placardEl;
    if (!host) return;

    if (!this.visible) {
      host.replaceChildren();
      this.voiceCard = null;
      this.bandEls = [];
      void Bridge.desktopHot([]);
      return;
    }

    if (this.menuOpen) {
      host.replaceChildren();
      this.voiceCard = null;
      this.bandEls = [];
      const mode = this.smartMode();
      const menu = document.createElement("div");
      menu.className = "mochi-menu";
      const addItem = (label: string, action: string, danger = false) => {
        const b = document.createElement("button");
        if (danger) b.className = "danger";
        b.textContent = label;
        b.addEventListener("click", (e) => {
          e.stopPropagation();
          this.menuOpen = false;
          void FlowBridge.pillAction(action);
          this.renderPlacard();
        });
        menu.append(b);
      };
      if (mode === "stopped") {
        addItem(t("Start voice"), "voiceToggle");
      } else {
        addItem(mode === "paused" ? t("Resume") : t("Pause"), mode === "paused" ? "voiceResume" : "voicePause");
        addItem(mode === "muted" ? t("Unmute mic") : t("Mute mic"), "voiceMute");
        addItem(t("End session"), "voiceStop", true);
      }
      addItem(this.voice?.pcArmed ? t("PC control: ON") : t("PC control: OFF"), "voiceTogglePc");
      addItem(t("Voice & Live settings…"), "voiceSettings");
      host.append(menu);
      this.reportHot();
      return;
    }

    const v = this.voice;
    if (v) {
      if (!this.voiceCard) {
        host.replaceChildren();
        const card = document.createElement("div");
        card.className = "mochi-card voice";
        const top = document.createElement("div");
        top.className = "mochi-top";
        const chip = document.createElement("span");
        const bars = document.createElement("span");
        bars.className = "mochi-bars";
        const barDots: HTMLElement[] = [];
        for (let i = 0; i < 9; i++) {
          const dot = document.createElement("i");
          bars.append(dot);
          barDots.push(dot);
        }
        const btn = document.createElement("button");
        const glyph = document.createElement("span");
        glyph.className = "glyph";
        btn.append(glyph);
        btn.addEventListener("click", (e) => {
          e.stopPropagation();
          void FlowBridge.voiceSmartToggle();
        });
        btn.addEventListener("contextmenu", (e) => {
          e.preventDefault();
          e.stopPropagation();
          this.menuOpen = true;
          this.renderPlacard();
        });
        top.append(chip, bars, btn);
        const heard = document.createElement("div");
        heard.className = "mochi-heard";
        const action = document.createElement("div");
        action.className = "mochi-action";
        const answer = document.createElement("div");
        answer.className = "mochi-answer";
        card.append(top, heard, action, answer);
        host.append(card);
        this.voiceCard = { el: card, chip, btn, heard, action, answer, bars: barDots };
        this.bandEls = barDots;
      }
      const vc = this.voiceCard;
      vc.chip.className = v.pcArmed ? "mochi-chip armed" : "mochi-chip";
      vc.chip.textContent = v.pcArmed ? t("PC") : t("Chat");
      const mode = this.smartMode();
      vc.btn.className = `mochi-smart ${mode}`;
      vc.btn.title = mode === "listening"
        ? t("Listening · Click to pause · Right-click for menu")
        : mode === "muted"
          ? t("Mic muted · Click to unmute · Right-click for menu")
          : mode === "paused"
            ? t("Paused · Click to resume · Right-click for menu")
            : t("Stopped · Click to start · Right-click for menu");
      const heardText = v.heard || (v.paused ? t("Paused") : v.muted ? t("Mic muted") : t("Listening…"));
      vc.heard.textContent = this.tailCaption(heardText, 110);
      if (v.action) {
        vc.action.style.display = "";
        vc.action.textContent = v.action;
      } else {
        vc.action.style.display = "none";
        vc.action.textContent = "";
      }
      if (v.answer) {
        vc.answer.style.display = "";
        vc.answer.textContent = this.tailCaption(v.answer, 170);
      } else {
        vc.answer.style.display = "none";
        vc.answer.textContent = "";
      }
      this.reportHot();
      return;
    }

    host.replaceChildren();
    this.voiceCard = null;
    this.bandEls = [];

    const n = this.notif;
    if (n && !v) {
      const card = document.createElement("div");
      card.className = "mochi-card notif";
      const top = document.createElement("div");
      top.className = "mochi-top";
      const appName = document.createElement("span");
      appName.className = "mochi-notif-app";
      appName.textContent = n.appName || t("Notifications");
      const dismiss = document.createElement("button");
      dismiss.className = "mochi-dismiss";
      dismiss.textContent = "×";
      dismiss.title = t("Close");
      dismiss.addEventListener("click", (e) => {
        e.stopPropagation();
        this.clearNotifTimer();
        this.notif = null;
        this.renderPlacard();
      });
      top.append(appName, dismiss);
      card.append(top);
      if (n.title) {
        const title = document.createElement("div");
        title.className = "mochi-notif-title";
        title.textContent = n.title;
        card.append(title);
      }
      if (n.body) {
        const body = document.createElement("div");
        body.className = "mochi-notif-body";
        body.textContent = n.body;
        card.append(body);
      }
      card.addEventListener("pointerenter", () => { this.notifHovered = true; });
      card.addEventListener("pointerleave", () => { this.notifHovered = false; });
      card.addEventListener("click", (e) => {
        e.stopPropagation();
        this.clearNotifTimer();
        this.notif = null;
        this.renderPlacard();
        void Bridge.desktopOpenBell();
      });
      host.append(card);
    }

    this.reportHot();
  }

  private reportHot() {
    const host = this.placardEl;
    if (!host || !this.visible) {
      void Bridge.desktopHot([]);
      return;
    }
    const rects: [number, number, number, number][] = [];
    for (const child of Array.from(host.children)) {
      const r = child.getBoundingClientRect();
      if (r.width > 0 && r.height > 0) {
        rects.push([r.left - 4, r.top - 4, r.width + 8, r.height + 8]);
      }
    }
    void Bridge.desktopHot(rects);
  }

  private local(e: MouseEvent): Point {
    return { x: e.clientX - this.anchorX() - this.offset.x, y: e.clientY - 20 - this.offset.y };
  }

  private wireInput() {
    document.addEventListener("pointerdown", (e) => {
      Sound.resume();
      if (e.button !== 0 || !isOverBody(this.local(e))) return;
      this.press = { client: this.local(e), screen: { x: e.screenX, y: e.screenY } };
      this.dragging = false;
      try {
        document.documentElement.setPointerCapture(e.pointerId);
      } catch {
        /* capture is a nicety */
      }
    });

    document.addEventListener("pointermove", (e) => {
      if (!this.dragging) this.notePointer(this.local(e));
      const press = this.press;
      if (!press) return;
      if (!this.dragging) {
        const l = this.local(e);
        if (Math.hypot(l.x - press.client.x, l.y - press.client.y) <= DRAG_THRESHOLD) return;
        this.beginDrag();
      }
      this.dragTo(e);
    });

    document.addEventListener("pointerup", (e) => {
      const press = this.press;
      this.press = null;
      if (!press) return;
      if (this.dragging) {
        this.endDrag(e);
        return;
      }
      // Single click → poke, once it is clear it isn't a double click.
      this.cancelPoke();
      this.pokeTimer = window.setTimeout(() => {
        this.pokeTimer = null;
        this.lastAgentActive = performance.now();
        this.wake();
        this.engine.slap();
        this.schedule();
      }, DOUBLE_CLICK_MS);
    });

    document.addEventListener("dblclick", (e) => {
      if (!isOverBody(this.local(e))) return;
      this.cancelPoke();
      void emitToWindow(ISLAND, DESKTOP_EVENTS.home);
    });

    document.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      if (!isOverBody(this.local(e))) return;
      if (this.voice) {
        this.menuOpen = !this.menuOpen;
        this.renderPlacard();
      } else {
        void emitToWindow(ISLAND, DESKTOP_EVENTS.wardrobe);
      }
    });

    document.addEventListener("pointerleave", () => {
      if (this.mode !== "poll" && !this.dragging) this.cursor = null;
    });

    // A layer-shell drag stretches the window over the display; once it is
    // back to its own size, so is the canvas.
    window.addEventListener("resize", () => {
      if (!this.dragging && window.innerWidth <= PANEL_SIZE + 20) this.setOffset({ x: 0, y: 0 });
    });
  }

  private cancelPoke() {
    if (this.pokeTimer != null) window.clearTimeout(this.pokeTimer);
    this.pokeTimer = null;
  }

  private beginDrag() {
    this.dragging = true;
    this.cancelPoke();
    this.dragOrigin = null;
    this.dragTopLeft = null;
    void Bridge.desktopDragBegin().then((pos) => {
      if (!pos) {
        this.dragging = false;
        this.press = null;
        return;
      }
      this.dragOrigin = { x: pos[0], y: pos[1] };
    });
  }

  /** Linux: the page drives the drag. Windows: the cursor poll carries him. */
  private dragTo(e: PointerEvent) {
    const origin = this.dragOrigin;
    const press = this.press;
    if (!origin || !press || this.mode === "poll") return;
    if (this.mode === "layer") {
      const applied = window.innerWidth > PANEL_SIZE + 20;
      const topLeft = layerDragTopLeft(origin, { x: e.clientX, y: e.clientY }, press.client, applied);
      this.dragTopLeft = topLeft;
      this.setOffset(applied ? topLeft : { x: topLeft.x - origin.x, y: topLeft.y - origin.y });
      return;
    }
    if (this.mode === "window") {
      const topLeft = windowDragTopLeft(origin, { x: e.screenX, y: e.screenY }, press.screen, this.dpr());
      this.dragTopLeft = topLeft;
      if (this.moveFrame) return;
      this.moveFrame = true;
      requestAnimationFrame(() => {
        this.moveFrame = false;
        const p = this.dragTopLeft;
        if (p && this.dragging) void Bridge.desktopDragMove(p.x, p.y);
      });
    }
  }

  private endDrag(e: PointerEvent) {
    this.dragTo(e);
    this.dragging = false;
    const topLeft = this.dragTopLeft;
    this.dragOrigin = null;
    this.dragTopLeft = null;
    if (this.mode === "poll" || !topLeft) return;
    void Bridge.desktopDragEnd(Math.round(topLeft.x), Math.round(topLeft.y));
  }

  private setOffset(p: Point) {
    this.offset = p;
    this.canvas.style.left = `${this.anchorX() + p.x}px`;
    this.canvas.style.top = `${20 + p.y}px`;
  }
}

const canvas = document.getElementById("mochi");
if (canvas instanceof HTMLCanvasElement) void new DesktopMochi(canvas).start();

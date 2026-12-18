// Entry point: boot the bridge, wire the island, start the greeting.

import "./style.css";
import { Bridge, IS_TAURI, onEvent, type SystemStatsPayload } from "./core/bridge";
import { parseAntigravityPlan } from "./core/plan";
import { MachineVitals } from "./mochi/vitals";
import { Sound } from "./core/sound";
import { State, type Settings } from "./core/state";
import { Island } from "./island/island";
import { registerHookHandlers } from "./island/hooks";
import { registerPhoneLink } from "./island/phone-link";
import { registerIntegrationHandlers, refreshConfigured } from "./island/integrations";
import { registerShortcutHandlers } from "./island/shortcuts";
import { registerVoiceHandlers } from "./island/voice";
import { applySpotify, registerSpotifyHandlers } from "./island/spotify";
import { registerWhatsAppHandlers } from "./island/whatsapp";
import { SPOTIFY_ID } from "./core/spotify";
import { Recap } from "./recap/recap";
import { Updates } from "./island/update";
import { WhatsNew } from "./whats-new/controller";
import { onLanguageChange, resolveLanguage, setLanguage, systemLanguages, t } from "./i18n/i18n";

/** Shows the language Settings asks for ("" = the system's, when Coucou has it). */
function applyLanguage() {
  setLanguage(resolveLanguage(State.settings.language, systemLanguages()));
}

async function main() {
  const root = document.getElementById("root");
  if (!root) return;

  void Sound.preload();

  // Before the island exists: its canvases size their bitmaps from the pixel
  // ratio once, so the zoom correction has to land first. If zoom was adjusted,
  // wait until the ratio updates (or up to 500ms) so nothing is sized against
  // the stale value.
  const dprBefore = window.devicePixelRatio || 1;
  const zoomChanged = await Bridge.fitZoom(dprBefore);
  if (zoomChanged) {
    for (let i = 0; i < 20 && window.devicePixelRatio === dprBefore; i++) {
      await new Promise((r) => setTimeout(r, 25));
    }
  }

  const island = new Island(root);
  // The dev previews (dev/*.html) drive the island from the console.
  if (import.meta.env.DEV) Object.assign(window, { __island: island, __state: State });

  const boot = await Bridge.boot();
  if (boot) {
    State.settings = { ...State.settings, ...boot.settings };
  }
  // A language change redraws the island in place: the texts given as tl(…)
  // relabel themselves (views/dom.ts) and the views redraw the rest on this
  // sync. Nothing is rebuilt, so tasks, steps and the chat stay as they are.
  onLanguageChange(() => State.notify());
  applyLanguage();
  // Rust shows the tray and its errors in the same language as the webview.
  void Bridge.setSystemLanguages(systemLanguages());
  island.applySettings();
  State.loadIntegrationTasks();
  if (boot && !boot.cursorPoll) island.followPageCursor();
  await island.desktop.init();

  await onEvent<{ x: number; y: number }>("cursor", ({ x, y }) => island.onCursor(x, y));
  await onEvent<boolean>("pointer-inside", (inside) => island.setPointerInside(inside));
  await onEvent<null>("closed-hover", () => island.wakeFromClosed());

  /** Pause has to reach Rust too, or the pollers keep calling out. */
  const setPaused = (on: boolean) => {
    if (State.paused === on) return;
    State.paused = on;
    void Bridge.setPaused(on);
  };

  await onEvent<string>("tray", (what) => {
    switch (what) {
      case "settings":
        setPaused(false);
        island.alert("settings");
        break;
      case "open":
        setPaused(false);
        island.alert(State.defaultView());
        break;
      case "recap":
        setPaused(false);
        void Recap.open(island);
        break;
      case "wardrobe":
        setPaused(false);
        island.alert("wardrobe");
        break;
      // "Update Coucou to X…", only in the menu while a new version is out.
      case "update":
        setPaused(false);
        Updates.show();
        break;
      case "pause":
        setPaused(!State.paused);
        if (State.paused) island.fsm.forceHidden();
        else island.reveal();
        break;
    }
  });

  const checkZoom = async () => {
    const dpr = window.devicePixelRatio || 1;
    await Bridge.fitZoom(dpr);
  };

  await onEvent<null>("screen-changed", async () => {
    await checkZoom();
    void Bridge.reposition();
    island.ensureRunning();
  });

  // A query only matches the ratio it was made for: once it changes, watch the
  // new one, or the next monitor's scale goes unnoticed and the zoom stays wrong.
  // One frame redraws Mochi at the new ratio, even while the loop is idle.
  const watchRatio = () => {
    window
      .matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`)
      .addEventListener?.("change", () => {
        watchRatio();
        void checkZoom();
        island.ensureRunning();
      }, { once: true });
  };
  watchRatio();

  window.addEventListener(
    "wheel",
    (e) => {
      if (e.ctrlKey) e.preventDefault();
    },
    { passive: false }
  );
  window.addEventListener("keydown", (e) => {
    if (e.ctrlKey && (e.key === "+" || e.key === "-" || e.key === "=" || e.key === "0")) {
      e.preventDefault();
    }
  });

  // Settings → Reload sounds: read the sounds folder again, and let them hear it.
  await onEvent<null>("sounds-changed", () => {
    void Sound.reload().then(() => Sound.play("pop"));
  });

  // The settings window writes preferences; apply them here without a restart.
  await onEvent<Settings>("settings-changed", (s) => {
    const previousMain = State.mainPillId;
    State.settings = { ...State.settings, ...s };
    applyLanguage();
    island.applySettings();
    island.syncStatsPolling();
    State.loadIntegrationTasks();
    // A new main tool comes to the front, as on macOS.
    if (State.mainPillId !== previousMain) State.setFocus(State.mainPillId);
    void refreshConfigured();
  });

  await onEvent<unknown>("antigravity-plan-usage", (raw) => {
    const usage = parseAntigravityPlan(raw);
    if (usage) {
      State.antigravityPlanUsage = usage;
      State.notify();
    }
  });

  await onEvent<SystemStatsPayload>("system-stats", (stats) => {
    State.systemStats = stats;
    const vitals = MachineVitals.evaluate(stats, State.settings.showMachineVitals);
    const bot = document.getElementById("bot-canvas");
    if (bot) bot.title = vitals.summary ?? "";
    State.notify();
  });

  registerHookHandlers(island);
  registerPhoneLink(island);
  registerIntegrationHandlers(island);
  registerShortcutHandlers(island, () => setPaused(false));
  registerVoiceHandlers();
  registerSpotifyHandlers(island);
  registerWhatsAppHandlers(island);
  // New versions: Rust offers the card, the island opens it when nothing else waits.
  await Updates.register(island);
  // Rust may have read Spotify / SMTC before this page listened: ask once.
  if (State.settings.music.enabled || State.settings.activeIntegrations.includes(SPOTIFY_ID)) {
    void Bridge.spotifyRefresh().then((s) => s && applySpotify(island, s));
  }

  await onEvent<number[]>("music-bands", (bands) => {
    State.musicBands = bands;
    if (State.mode === "expanded" && State.view === "music") State.notify();
  });

  await onEvent("clipboard-updated", () => {
    if (State.settings.clipboard.enabled) {
      void Bridge.clipboardList().then((items) => {
        if (items) State.clipboardEntries = items;
        State.notify();
      });
    }
  });

  await onEvent<import("./core/focus").FocusSnapshot>("focus-updated", (snap) => {
    State.focusSnapshot = snap;
    State.notify();
  });

  await onEvent<string>("coucoudoro-cue", (cue) => {
    Sound.play(cue === "breakStarts" ? "complete" : "blip");
    island.showBanner({
      id: `focus-${Date.now()}`,
      kind: "focus",
      title: cue === "breakStarts" ? t("Break started") : t("Focus started"),
      detail: cue === "breakStarts" ? t("Step away for a moment") : t("Back to deep work"),
      accent: cue === "breakStarts" ? "#34d399" : "#f97316",
    });
  });

  await onEvent<import("./core/focus").BluetoothDeviceInfo>("bluetooth-connected", (dev) => {
    if (!State.settings.bell.bluetoothBannerEnabled) return;
    Sound.play("pop");
    island.showBanner({
      id: `bt-${dev.id}-${Date.now()}`,
      kind: "bluetooth",
      title: dev.name,
      detail: dev.isAudio ? t("Audio connected") : t("Connected"),
      badge: dev.batteryPercent != null ? `${dev.batteryPercent}%` : undefined,
      accent: "#38bdf8",
    });
  });

  await onEvent<import("./core/focus").BluetoothDeviceInfo[]>("bluetooth-updated", (list) => {
    State.bluetoothDevices = list;
    State.notify();
  });

  await onEvent<import("./core/focus").WinNotificationItem>("win-notification", (item) => {
    if (!State.settings.bell.toastBannersEnabled) return;
    island.showBanner({
      id: `toast-${item.id}`,
      kind: "toast",
      title: item.appName,
      detail: item.title || item.body,
      accent: "#a855f7",
    });
  });

  await onEvent<import("./core/focus").WinNotificationItem[]>("win-notifications-updated", (list) => {
    State.winNotifications = list;
    State.notify();
  });

  await onEvent<import("./core/focus").PrivacyIndicators>("privacy-updated", (priv) => {
    State.privacyIndicators = priv;
    State.notify();
  });

  await onEvent<import("./core/capture").CaptureItem>("capture-ready", (item) => {
    Sound.play("gulp");
    State.lastCapture = item;
    State.captureItems = [item, ...State.captureItems.filter((x) => x.id !== item.id)];
    island.emote("happy");
    island.expand("capture");
  });

  await onEvent<import("./core/capture").RecorderStatus>("recorder-status", (st) => {
    State.recorderStatus = st;
    State.notify();
  });

  await onEvent("coucou://wake-word-detected", () => {
    if (!State.paused) {
      island.emote("surprised");
      if (State.mode === "hidden") island.revealSilently();
    }
  });

  // Monday recap: app start (greeting over), an agent starting work, waking up.
  const checkRecap = () => void Recap.check(island);
  // What's new, once after an update: when the greeting is over, or a few
  // seconds in when there is no greeting (the card waits for a quiet island).
  const whatsNew = () => void WhatsNew.launch(island);
  island.onGreetingDone = () => {
    checkRecap();
    whatsNew();
  };
  window.setTimeout(whatsNew, 8000);
  island.onWake = checkRecap;
  await onEvent<null>("recap-check", checkRecap);

  island.launch();

  // In a plain browser there is no wake strip behind the cursor: make the whole
  // page wake the island so the visuals can be checked with `npm run dev`.
  if (!IS_TAURI) {
    document.addEventListener("click", () => Sound.resume(), { once: true });
  }
}

void main();
